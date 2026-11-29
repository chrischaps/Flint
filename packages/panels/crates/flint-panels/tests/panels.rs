//! Comic panels (#880, ADR 0120): a page of panels drawn on a live
//! renderer, each panel its own camera and look at its own size, with no
//! validation error; a whole-frame panel is the frame byte for byte, and a
//! cut away and back draws the same page again from the views it kept.
//!
//! The renderer is given the package's [`PanelComposer`], as a host makes
//! it from the package list (`Registry::view_composer`, #1739). A scene's
//! `[panels]` reaches it through `bind_scene_views` (the scene load, which
//! forgets the views kept) and a script's cut through `edit_views` (which
//! keeps them).
//!
//! These need a GPU adapter. Without one each test prints a note and passes.

#![allow(clippy::disallowed_methods)] // the test's own targets and read-backs, not the renderer's, so uncounted (#1091)

// The renderer's own harness: one device for the binary (#598)
#[path = "../../../../../crates/flint-render/tests/shared_gpu/mod.rs"]
mod shared_gpu;

use flint_ecs::FlintWorld;
use flint_import::ImportedMaterial;
use flint_panels::{PanelComposer, PanelLayout};
use flint_render::{Camera, QualitySettings, RendererConfig, SceneRenderer, Vertex};

const W: u32 = 160;
const H: u32 = 96;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

struct Gpu {
    device: &'static wgpu::Device,
    queue: &'static wgpu::Queue,
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    _lease: shared_gpu::Lease,
}

/// The shared device (#598), alongside the other tests holding it. Frames
/// are drawn in an error scope, which since wgpu 28 is this thread's alone.
fn gpu() -> Option<Gpu> {
    let lease = shared_gpu::lease()?;
    let shared = lease.gpu;
    let device = &shared.device;
    let target = |format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: W,
                height: H,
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
        device,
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
    (vertices, vec![0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2])
}

/// A ground and a red slab over it, and the slab's name to follow.
fn scene(gpu: &Gpu) -> (SceneRenderer, FlintWorld) {
    let mut renderer = SceneRenderer::new_headless(
        gpu.device,
        gpu.queue,
        FORMAT,
        W,
        H,
        RendererConfig {
            composer: Some(Box::<PanelComposer>::default()),
            ..Default::default()
        },
    );
    let mut world = FlintWorld::new();
    for (name, (vertices, indices), y) in [
        ("ground", square(6.0, 0.0, [0.8, 0.8, 0.8, 1.0]), 0.0),
        ("slab", square(1.5, 0.0, [0.9, 0.3, 0.2, 1.0]), 2.0),
    ] {
        renderer.load_procedural_mesh(
            gpu.device,
            name,
            &vertices,
            &indices,
            ImportedMaterial::vertex_colored(name),
        );
        let id = world.spawn(name).unwrap();
        let mut transform = toml::Table::new();
        transform.insert(
            "position".into(),
            toml::Value::Array(vec![0.0.into(), y.into(), 0.0.into()]),
        );
        world
            .set_component(id, "transform", transform.into())
            .unwrap();
        let mut model = toml::Table::new();
        model.insert("asset".into(), name.into());
        model.insert("runtime".into(), true.into());
        world.set_component(id, "model", model.into()).unwrap();
    }
    (renderer, world)
}

fn layout(text: &str) -> Option<PanelLayout> {
    let table: toml::Table = text.parse().unwrap();
    PanelLayout::parse(table["panels"].as_table().unwrap()).unwrap()
}

/// A scene's load with `text` as its tables: its `[panels]`, the last
/// scene's views forgotten.
fn load(renderer: &mut SceneRenderer, text: &str) {
    let tables: toml::Table = text.parse().unwrap();
    renderer.bind_scene_views(&tables, "test", None);
}

/// A script's cut to `layout`, keeping the views.
fn cut(renderer: &mut SceneRenderer, layout: Option<PanelLayout>) {
    renderer
        .edit_views::<PanelComposer, _>(|composer, looks| composer.set_layout(layout, looks))
        .expect("the renderer has the panels' composer");
}

/// A wide panel at the frame's camera beside one looking down on the slab,
/// inverted: every pixel of the second is its own look.
const TWO: &str = r#"
    [panels]
    gutter = 8
    border = 2
    gutter_color = [1.0, 1.0, 0.0]
    border_color = [0.0, 0.0, 1.0]
    [panels.panel.wide]
    rect = [0.0, 0.0, 0.5, 1.0]
    [panels.panel.down]
    rect = [0.5, 0.0, 0.5, 1.0]
    follow = "slab"
    position = [0.0, 6.0, 0.1]
    fov = 50
    [panels.panel.down.post_process.styles.invert]
"#;

impl Gpu {
    fn frame(&self, renderer: &mut SceneRenderer, world: &FlintWorld) -> Vec<u8> {
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        renderer.prepare(
            self.device,
            self.queue,
            world,
            &flint_render::FrameInputs::default(),
        );
        renderer.render_frame_to(
            self.device,
            self.queue,
            &self.depth_view,
            &frame_camera(),
            &self.color_view,
            Some(world),
        );
        let pixels = self.read();
        if let Some(e) = pollster::block_on(scope.pop()) {
            panic!("validation error: {e}");
        }
        pixels
    }

    fn read(&self) -> Vec<u8> {
        let row = (W * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (row * H) as u64,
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
                width: W,
                height: H,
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
        let mut out = Vec::with_capacity((W * H * 4) as usize);
        for y in 0..H {
            let at = (row * y) as usize;
            out.extend_from_slice(&data[at..at + (W * 4) as usize]);
        }
        out
    }
}

/// The frame's camera, at the frame's shape as a host keeps it
fn frame_camera() -> Camera {
    Camera {
        aspect: W as f32 / H as f32,
        ..Camera::default()
    }
}

/// `FLINT_PANELS_DUMP=<dir>` writes a frame there, to look at a failure.
fn dump(name: &str, frame: &[u8]) {
    if let Some(dir) = flint_core::env::PANELS_DUMP.path() {
        let path = dir.join(format!("{name}.png"));
        image::save_buffer(path, frame, W, H, image::ColorType::Rgba8).unwrap();
    }
}

fn pixel(frame: &[u8], x: u32, y: u32) -> [u8; 4] {
    let at = ((y * W + x) * 4) as usize;
    frame[at..at + 4].try_into().unwrap()
}

#[test]
fn a_whole_frame_panel_is_the_frame_byte_for_byte() {
    let gpu = gpu_or_skip!();
    let (mut renderer, world) = scene(&gpu);
    let plain = gpu.frame(&mut renderer, &world);
    load(
        &mut renderer,
        "[panels]\ngutter = 0\nborder = 0\n[panels.panel.all]\nrect = [0, 0, 1, 1]\n",
    );
    let page = gpu.frame(&mut renderer, &world);
    dump("whole_plain", &plain);
    dump("whole_page", &page);
    assert_eq!(renderer.view_submissions(), 1);
    assert!(
        plain == page,
        "a whole-frame panel at the frame's camera and look moved {} pixels",
        plain
            .chunks(4)
            .zip(page.chunks(4))
            .filter(|(a, b)| a != b)
            .count()
    );
}

#[test]
fn two_panels_draw_their_own_cameras_and_looks_on_a_page() {
    let gpu = gpu_or_skip!();
    let (mut renderer, world) = scene(&gpu);
    let plain = gpu.frame(&mut renderer, &world);
    let plain_again = gpu.frame(&mut renderer, &world);
    dump("plain", &plain);
    dump("plain_again", &plain_again);
    load(&mut renderer, TWO);
    let page = gpu.frame(&mut renderer, &world);
    dump("two", &page);
    // One submission a panel, the last in the caller's
    assert_eq!(renderer.view_submissions(), 2);
    assert_eq!(renderer.views_kept(), 2);
    // The gutter round the page and between the panels, the ink round each
    assert_eq!(pixel(&page, 0, 0), [255, 255, 0, 255]);
    assert_eq!(pixel(&page, W / 2, H / 2), [255, 255, 0, 255]);
    assert_eq!(pixel(&page, 8, H / 2), [0, 0, 255, 255]);
    assert_eq!(pixel(&page, W - 9, H / 2), [0, 0, 255, 255]);
    // The second panel looks down on the slab, inverted: mostly the slab's
    // inverse (cyan-ish: red low, green and blue high)
    let c = pixel(&page, W * 3 / 4, H / 2);
    assert!(
        c[0] < c[1] && c[0] < c[2],
        "the down panel's centre is {c:?}"
    );
    // And the frame is the page, not the plain frame under it
    assert_ne!(pixel(&plain, W * 3 / 4, H / 2), c);
}

#[test]
fn a_cut_away_and_back_draws_the_same_page_from_the_views_kept() {
    let gpu = gpu_or_skip!();
    let (mut renderer, world) = scene(&gpu);
    let plain = gpu.frame(&mut renderer, &world);
    load(&mut renderer, TWO);
    let first = gpu.frame(&mut renderer, &world);
    // Cut to one view: the frame as it was, the window's own resources
    // untouched by the panels'
    cut(&mut renderer, None);
    let one = gpu.frame(&mut renderer, &world);
    dump("cut_plain", &plain);
    dump("cut_one", &one);
    assert!(
        plain == one,
        "one view after the page isn't the plain frame"
    );
    // And back: no new views, the same page
    cut(&mut renderer, layout(TWO));
    let again = gpu.frame(&mut renderer, &world);
    assert_eq!(renderer.views_kept(), 2);
    assert!(first == again, "the page drawn again differs");
    // A steady page makes no bind groups a frame in the chain it swaps in
    let kept = renderer.kept_post_binds();
    gpu.frame(&mut renderer, &world);
    assert_eq!(renderer.kept_post_binds(), kept);
}

#[test]
fn panels_draw_under_msaa_and_a_render_scale() {
    let gpu = gpu_or_skip!();
    let (mut renderer, world) = scene(&gpu);
    load(&mut renderer, TWO);
    gpu.frame(&mut renderer, &world);
    let q = QualitySettings {
        msaa: 4,
        render_scale: 0.5,
        ..QualitySettings::default()
    };
    renderer.set_quality(gpu.device, &q);
    let page = gpu.frame(&mut renderer, &world);
    assert_eq!(pixel(&page, 0, 0), [255, 255, 0, 255]);
    renderer.set_quality(gpu.device, &QualitySettings::default());
    gpu.frame(&mut renderer, &world);
}

/// The `panels` module's edits (#880), as the package's subsystem lays them
/// on the renderer's composer (#1739): a panel added to a frame with none,
/// a second, one removed, a bad table refused with the page kept, and the
/// page cleared back to the plain frame.
#[test]
fn a_scripts_edits_lay_out_and_clear_the_page() {
    use flint_panels::composer::{edit, PanelEdit};
    let gpu = gpu_or_skip!();
    let (mut renderer, world) = scene(&gpu);
    let plain = gpu.frame(&mut renderer, &world);
    let keys = |text: &str| -> toml::Table { text.parse().unwrap() };
    let panels = |renderer: &SceneRenderer| -> Vec<String> {
        let composer = renderer.view_composer::<PanelComposer>().unwrap();
        composer.layout().map_or_else(Vec::new, |l| {
            l.panels.iter().map(|p| p.name.clone()).collect()
        })
    };
    let set_panel = |name: &str, text: &str| PanelEdit::SetPanel {
        name: name.into(),
        keys: keys(text),
    };
    edit(
        &mut renderer,
        "set_panel",
        &set_panel("left", "rect = [0.0, 0.0, 0.5, 1.0]"),
    );
    gpu.frame(&mut renderer, &world);
    assert_eq!(panels(&renderer), ["left"]);
    assert_eq!(renderer.view_submissions(), 1);
    edit(
        &mut renderer,
        "set_panel",
        &set_panel("right", "rect = [0.5, 0.0, 0.5, 1.0]"),
    );
    gpu.frame(&mut renderer, &world);
    assert_eq!(panels(&renderer), ["left", "right"]);
    assert_eq!(renderer.view_submissions(), 2);
    edit(
        &mut renderer,
        "remove_panel",
        &PanelEdit::RemovePanel {
            name: "left".into(),
        },
    );
    assert_eq!(panels(&renderer), ["right"]);
    // A key no page takes: refused, the page as it was
    let bad = PanelEdit::SetPanels {
        layout: keys("gutters = 3\n[panel.a]\nrect = [0, 0, 1, 1]\n"),
    };
    edit(&mut renderer, "set_panels", &bad);
    assert_eq!(panels(&renderer), ["right"]);
    edit(&mut renderer, "clear_panels", &PanelEdit::ClearPanels);
    assert!(panels(&renderer).is_empty());
    let one = gpu.frame(&mut renderer, &world);
    assert!(plain == one, "a cleared page isn't the plain frame");
}
