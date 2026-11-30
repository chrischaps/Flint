//! A HUD sprite wider than egui's default texture side, through the
//! headless painter `flint render --scripts` uses (#1838): Float's title,
//! 2713 x 332, panicked there while the window drew it.

use super::headless_hud::HeadlessHud;
use super::hud_render::sprite_image;
use super::scene_entry_tests::gpu;
use flint_core::project::AssetScope;
use flint_render::HeadlessContext;
use flint_script::context::{DrawCommand, DrawItem};
use std::path::PathBuf;

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
/// The target's side, in pixels and points.
const SIDE: u32 = 64;

/// A scene folder of its own with `sprites/<name>`: red on its left half,
/// blue on its right.
fn scene_with_sprite(name: &str, w: u32, h: u32) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("flint-headless-hud-{}-{name}", std::process::id()));
    let sprites = dir.join("sprites");
    std::fs::create_dir_all(&sprites).unwrap();
    let image =
        image::RgbaImage::from_fn(w, h, |x, _| image::Rgba(if x < w / 2 { RED } else { BLUE }));
    image.save(sprites.join(name)).unwrap();
    dir
}

/// A target on the shared device, apart from its own `color_view`, which
/// other tests draw into: sRGB, painted through its plain twin.
fn target(gpu: &HeadlessContext) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("headless HUD test target"),
        size: wgpu::Extent3d {
            width: SIDE,
            height: SIDE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[wgpu::TextureFormat::Rgba8Unorm],
    })
}

/// The target's pixel at `(x, y)`.
fn pixel_at(gpu: &HeadlessContext, texture: &wgpu::Texture, x: u32, y: u32) -> [u8; 4] {
    let row = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT.max(SIDE * 4);
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("headless HUD test read-back"),
        size: (row * SIDE) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(SIDE),
            },
        },
        texture.size(),
    );
    gpu.queue.submit(Some(encoder.finish()));
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| r.unwrap());
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let bytes = slice.get_mapped_range().unwrap();
    let at = (y * row + x * 4) as usize;
    [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]
}

/// Paint `name`, drawn over the whole target, and say what lands left and
/// right of its middle.
fn paint_sprite(gpu: &HeadlessContext, name: &str, w: u32, h: u32) -> ([u8; 4], [u8; 4]) {
    let dir = scene_with_sprite(name, w, h);
    let texture = target(gpu);
    let mut hud = HeadlessHud::new(
        &gpu.device,
        &gpu.queue,
        texture.format(),
        AssetScope::for_dir(&dir),
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        format: Some(hud.view_format()),
        ..Default::default()
    });
    let sprite = DrawItem::unclipped(DrawCommand::Sprite {
        x: 0.0,
        y: 0.0,
        w: SIDE as f32,
        h: SIDE as f32,
        name: name.to_string(),
        uv: [0.0, 0.0, 1.0, 1.0],
        tint: [1.0; 4],
        layer: 0,
    });
    hud.paint(&gpu.device, &gpu.queue, &view, [SIDE, SIDE], 1.0, &[sprite]);
    let painted = (
        pixel_at(gpu, &texture, SIDE / 8, SIDE / 2),
        pixel_at(gpu, &texture, SIDE - SIDE / 8, SIDE / 2),
    );
    let _ = std::fs::remove_dir_all(&dir);
    painted
}

/// Float's title's size: past egui's own 2048, inside the device's.
#[test]
fn a_hud_sprite_wider_than_2048_px_paints_headless() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("headless HUD sprite test");
        return;
    };
    assert!(gpu.device.limits().max_texture_dimension_2d > 2713);
    let (left, right) = paint_sprite(gpu, "title_wide.png", 2713, 332);
    assert_eq!(left, RED, "the sprite's left half lands on the left");
    assert_eq!(right, BLUE, "and its right half on the right");
}

/// Past even the device's side: drawn from a smaller copy, in the same
/// place, never a panic.
#[test]
fn a_hud_sprite_past_the_devices_texture_side_paints_from_a_copy() {
    let Some(gpu) = gpu() else {
        flint_render::gpu_select::skip_without_gpu("headless HUD sprite test");
        return;
    };
    let wider = gpu.device.limits().max_texture_dimension_2d + 808;
    let (left, right) = paint_sprite(gpu, "past_the_side.png", wider, 4);
    assert_eq!(left, RED);
    assert_eq!(right, BLUE);
}

/// The fit itself, on egui's default 2048: the longest side comes down to
/// the limit, the shape kept, and egui takes it.
#[test]
fn a_sprite_past_the_limit_is_scaled_to_fit_it() {
    let rgba = image::RgbaImage::from_pixel(2713, 332, image::Rgba(RED));
    let image = sprite_image("title.png", rgba, 2048);
    assert_eq!(image.size, [2048, 251]);
    let ctx = egui::Context::default();
    let max_side = ctx.input(|i| i.max_texture_side);
    assert_eq!(max_side, 2048, "egui's default, which #1838 panicked on");
    let _ = ctx.load_texture("title.png", image, egui::TextureOptions::LINEAR);

    let small = image::RgbaImage::from_pixel(300, 20, image::Rgba(RED));
    assert_eq!(
        sprite_image("small.png", small, 2048).size,
        [300, 20],
        "a sprite inside the limit is as it was"
    );
}
