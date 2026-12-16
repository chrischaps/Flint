//! Sprites a script captures from the frame (#2354): `capture_to_sprite(name)`
//! copies the next frame presented into a texture the HUD knows by `name`,
//! so `draw_sprite(name, ..)` draws it from the frame after. A save slot's
//! thumbnail, a photo mode's last shot in a frame, a "share your run" card.
//!
//! # How
//!
//! Where #2349's pictures go to the CPU and a file, a sprite never leaves
//! the GPU. In the frame's own encoder, the frame is copied whole into a
//! scratch texture of its format (the swapchain can't be sampled; it can be
//! copied, which `surface_copyable` says), then a small pass draws that into
//! the sprite's own texture at the size asked for. A sprite smaller than the
//! frame takes several bilinear taps a pixel, enough to cover the pixels it
//! stands for (a box filter, not one tap that would shimmer), averaged in
//! linear light. The sprite is `Rgba8Unorm` holding display values, which
//! is how egui-wgpu keeps its own textures and samples them, and is
//! registered with the HUD's egui renderer as a native texture, so the
//! HUD's painter draws it as any sprite.
//!
//! `ui: false` copies before the HUD pass, as a picture's does; otherwise
//! after the HUD (and, presenting HDR, never: that swapchain can't be
//! copied, and scripts hear `sprite_capture_failed` saying so).
//!
//! # Lifetime
//!
//! A sprite is the player's, like the persist store: a scene transition
//! keeps it (a file's sprites are dropped there), a second capture to one
//! name replaces it (the same texture when the size is the same), and
//! `forget_sprite(name)` lets it go. A captured name hides a file of that
//! name until forgotten.
//!
//! Scripts hear `sprite_captured` with `#{ name, width, height }` in
//! `on_event` the frame after the copy, the frame it can first be drawn in.

use flint_render::gpu_counts::CountedDevice;
use flint_render::TrustedShader;
use flint_runtime::picture::{SPRITE_CAPTURED, SPRITE_CAPTURE_FAILED};
use flint_runtime::GameEvent;
use std::collections::HashMap;

/// The format of every captured sprite: display values, as egui-wgpu's own
/// textures are (it samples them as they are).
const SPRITE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// The most bilinear taps a side a sprite pixel takes: enough for a sprite
/// a sixteenth of the frame's side.
const MAX_TAPS: u32 = 8;

/// Why a capture can't be taken while the window presents HDR, or on a
/// surface the adapter won't let be copied.
pub const NOT_COPYABLE: &str =
    "the window's surface can't be copied on this adapter (no COPY_SRC; HDR output is one such)";

/// Why a capture can't be taken in a run that draws no frame.
pub const NO_FRAME: &str = "no frame is drawn in this run (a playtest draws with --render)";

/// One `capture_to_sprite`, waiting for a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpriteAsk {
    pub name: String,
    /// The HUD and UI documents in.
    pub ui: bool,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// A capture taken, or why not, for scripts' `on_event`.
#[derive(Debug, Clone, PartialEq)]
pub struct SpriteDone {
    pub name: String,
    /// The sprite's size, or why there is none.
    pub result: Result<(u32, u32), String>,
}

impl SpriteDone {
    /// The event scripts hear.
    pub fn event(&self) -> GameEvent {
        let mut data = toml::Table::new();
        data.insert("name".into(), self.name.clone().into());
        let name = match &self.result {
            Ok((w, h)) => {
                data.insert("width".into(), i64::from(*w).into());
                data.insert("height".into(), i64::from(*h).into());
                SPRITE_CAPTURED
            }
            Err(why) => {
                data.insert("error".into(), why.clone().into());
                SPRITE_CAPTURE_FAILED
            }
        };
        GameEvent::Custom {
            name: name.into(),
            data: toml::Value::Table(data),
        }
    }
}

/// The size a sprite is drawn at from a `frame` of that size: both sides
/// as asked; one, and the other keeps the frame's shape; neither, the
/// frame's own. Each side at least 1 and at most `max`.
pub fn sprite_size(
    frame: (u32, u32),
    width: Option<u32>,
    height: Option<u32>,
    max: u32,
) -> (u32, u32) {
    let (fw, fh) = (frame.0.max(1) as f64, frame.1.max(1) as f64);
    let (w, h) = match (width, height) {
        (Some(w), Some(h)) => (w as f64, h as f64),
        (Some(w), None) => (w as f64, (w as f64 * fh / fw).round()),
        (None, Some(h)) => ((h as f64 * fw / fh).round(), h as f64),
        (None, None) => (fw, fh),
    };
    let side = |v: f64| (v as u32).clamp(1, max.max(1));
    (side(w), side(h))
}

/// The bilinear taps a side for a sprite side `to` drawn from a frame side
/// `from`: each tap covers two frame pixels.
pub fn taps(from: u32, to: u32) -> u32 {
    (from as f64 / to.max(1) as f64 / 2.0)
        .ceil()
        .clamp(1.0, MAX_TAPS as f64) as u32
}

/// Whether a frame of `format` holds display values (a plain 8-bit
/// format, the web's canvas), so the pass decodes them before averaging;
/// an sRGB or float format samples as linear light already.
fn holds_display_values(format: wgpu::TextureFormat) -> bool {
    use wgpu::TextureFormat as F;
    matches!(format, F::Rgba8Unorm | F::Bgra8Unorm | F::Rgb10a2Unorm)
}

/// A sprite drawn from a frame.
struct Captured {
    texture: wgpu::Texture,
    id: egui::TextureId,
}

/// The frame copied, to be sampled: kept between captures of one size and
/// format.
struct Scratch {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

/// The pass that draws the frame into a sprite.
struct Blit {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct BlitParams {
    /// The sprite's size, then the taps a side.
    size_taps: [f32; 4],
    /// 1 when the frame holds display values, to decode before averaging.
    decode: [f32; 4],
}

const BLIT_WGSL: &str = r#"
struct Params {
    size_taps: vec4<f32>,
    decode: vec4<f32>,
};
@group(0) @binding(0) var frame: texture_2d<f32>;
@group(0) @binding(1) var frame_sampler: sampler;
@group(0) @binding(2) var<uniform> params: Params;

struct Out {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> Out {
    // One triangle over the whole target
    let x = f32((index << 1u) & 2u);
    let y = f32(index & 2u);
    var out: Out;
    out.position = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

fn linear_from_display(c: vec3<f32>) -> vec3<f32> {
    let low = c / 12.92;
    let high = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, c <= vec3<f32>(0.04045));
}

fn display_from_linear(c: vec3<f32>) -> vec3<f32> {
    let low = c * 12.92;
    let high = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, c <= vec3<f32>(0.0031308));
}

@fragment
fn fs_main(in: Out) -> @location(0) vec4<f32> {
    let taps = max(params.size_taps.zw, vec2<f32>(1.0));
    // What one sprite pixel covers of the frame, in uv
    let footprint = 1.0 / params.size_taps.xy;
    let nx = i32(taps.x);
    let ny = i32(taps.y);
    var sum = vec3<f32>(0.0);
    for (var j = 0; j < ny; j = j + 1) {
        for (var i = 0; i < nx; i = i + 1) {
            let at = (vec2<f32>(f32(i), f32(j)) + 0.5) / taps - 0.5;
            var c = textureSampleLevel(frame, frame_sampler, in.uv + at * footprint, 0.0).rgb;
            if (params.decode.x > 0.5) {
                c = linear_from_display(c);
            }
            sum = sum + c;
        }
    }
    let mean = clamp(sum / f32(nx * ny), vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(display_from_linear(mean), 1.0);
}
"#;

impl Blit {
    fn new(device: &wgpu::Device) -> Self {
        let module = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Captured Sprite Blit"),
            source: wgpu::ShaderSource::Wgsl(BLIT_WGSL.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Captured Sprite BGL"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Captured Sprite Layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
            label: Some("Captured Sprite Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: SPRITE_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Captured Sprite Sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            pipeline,
            layout,
            sampler,
        }
    }
}

/// The run's captured sprites, and the captures waiting for a frame.
#[derive(Default)]
pub struct CapturedSprites {
    asks: Vec<SpriteAsk>,
    sprites: HashMap<String, Captured>,
    scratch: Option<Scratch>,
    blit: Option<Blit>,
    /// Captures taken or refused since the last [`Self::take_done`].
    done: Vec<SpriteDone>,
}

impl CapturedSprites {
    /// A capture from the next frame. A second ask for one name in a frame
    /// replaces the first.
    pub fn ask(&mut self, ask: SpriteAsk) {
        self.asks.retain(|a| a.name != ask.name);
        self.asks.push(ask);
    }

    /// A capture refused before it reached a frame.
    pub fn refuse(&mut self, name: String, why: &str) {
        self.done.push(SpriteDone {
            name,
            result: Err(why.to_string()),
        });
    }

    /// Whether a capture waits for a frame.
    pub fn waiting(&self) -> bool {
        !self.asks.is_empty()
    }

    /// Whether `name` is a captured sprite or one asked for: never looked
    /// for as a file, so drawing it before its frame warns of nothing.
    pub fn knows(&self, name: &str) -> bool {
        self.sprites.contains_key(name) || self.asks.iter().any(|a| a.name == name)
    }

    /// The HUD's texture for the sprite `name`, once captured.
    pub fn id(&self, name: &str) -> Option<egui::TextureId> {
        self.sprites.get(name).map(|s| s.id)
    }

    /// Let the sprite `name` go, and any capture of it still waiting. True
    /// when there was one.
    pub fn forget(&mut self, name: &str, renderer: Option<&mut egui_wgpu::Renderer>) -> bool {
        let asked = self.asks.len();
        self.asks.retain(|a| a.name != name);
        let had = self.sprites.remove(name);
        if let (Some(sprite), Some(renderer)) = (&had, renderer) {
            renderer.free_texture(&sprite.id);
        }
        had.is_some() || self.asks.len() != asked
    }

    /// Build the pass now, if it isn't yet.
    pub fn prepare(&mut self, device: &wgpu::Device) {
        if self.blit.is_none() {
            flint_core::scope!("capture_to_sprite::prepare");
            self.blit = Some(Blit::new(device));
        }
    }

    /// The captures taken or refused since the last call, for scripts.
    pub fn take_done(&mut self) -> Vec<SpriteDone> {
        std::mem::take(&mut self.done)
    }

    /// Copy `frame` into each sprite asked for with the HUD in (`ui`) or
    /// out, in the frame's own encoder: before the HUD pass with `ui`
    /// false, after it with `ui` true. `copyable` is the surface's
    /// `COPY_SRC`. The sprites are registered with `renderer`, so the next
    /// frame's HUD draws them.
    pub fn copy(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::Texture,
        copyable: bool,
        ui: bool,
        renderer: &mut egui_wgpu::Renderer,
    ) {
        if self.asks.iter().all(|a| a.ui != ui) {
            return;
        }
        let (now, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.asks)
            .into_iter()
            .partition(|a| a.ui == ui);
        self.asks = later;
        if !copyable {
            for ask in now {
                self.refuse(ask.name, NOT_COPYABLE);
            }
            return;
        }
        let (fw, fh, format) = (frame.width(), frame.height(), frame.format());
        let scratch = self.scratch_for(device, fw, fh, format);
        encoder.copy_texture_to_texture(
            frame.as_image_copy(),
            scratch.texture.as_image_copy(),
            wgpu::Extent3d {
                width: fw,
                height: fh,
                depth_or_array_layers: 1,
            },
        );
        let max = device.limits().max_texture_dimension_2d;
        let decode = if holds_display_values(format) {
            1.0
        } else {
            0.0
        };
        let blit = self.blit.get_or_insert_with(|| Blit::new(device));
        let scratch_view = &self.scratch.as_ref().expect("made above").view;
        for ask in now {
            let (w, h) = sprite_size((fw, fh), ask.width, ask.height, max);
            // One capture's uniforms and bind group: captures are rare
            let params = BlitParams {
                size_taps: [w as f32, h as f32, taps(fw, w) as f32, taps(fh, h) as f32],
                decode: [decode, 0.0, 0.0, 0.0],
            };
            let uniforms = device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                label: Some("Captured Sprite Params"),
                contents: bytemuck::bytes_of(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let group = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("Captured Sprite Group"),
                layout: &blit.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(scratch_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&blit.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: uniforms.as_entire_binding(),
                    },
                ],
            });
            // The same texture when the size is: a second capture replaces
            // the first in place, its egui id kept
            let kept = self
                .sprites
                .get(&ask.name)
                .filter(|s| (s.texture.width(), s.texture.height()) == (w, h))
                .map(|s| s.texture.clone());
            let fresh = kept.is_none();
            let texture = kept.unwrap_or_else(|| {
                device.create_texture_counted(&wgpu::TextureDescriptor {
                    label: Some("Captured Sprite"),
                    size: wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: SPRITE_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Captured Sprite"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
                pass.set_pipeline(&blit.pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.draw(0..3, 0..1);
            }
            if fresh {
                let filter = wgpu::FilterMode::Linear;
                let id = match self.sprites.get(&ask.name) {
                    Some(old) => {
                        renderer
                            .update_egui_texture_from_wgpu_texture(device, &view, filter, old.id);
                        old.id
                    }
                    None => renderer.register_native_texture(device, &view, filter),
                };
                self.sprites
                    .insert(ask.name.clone(), Captured { texture, id });
            }
            self.done.push(SpriteDone {
                name: ask.name,
                result: Ok((w, h)),
            });
        }
    }

    /// The scratch texture for a frame of this size and format, made again
    /// when the window's size or format changed.
    fn scratch_for(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> &Scratch {
        let fits = self.scratch.as_ref().is_some_and(|s| {
            (s.texture.width(), s.texture.height(), s.texture.format()) == (width, height, format)
        });
        if !fits {
            let texture = device.create_texture_counted(&wgpu::TextureDescriptor {
                label: Some("Captured Sprite Frame"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.scratch = Some(Scratch { texture, view });
        }
        self.scratch.as_ref().expect("made above")
    }
}

impl super::PlayerApp {
    /// A script's `capture_to_sprite`: taken from the next frame drawn.
    /// With no frame to take it from (a playtest without `--render`),
    /// scripts hear why at once.
    pub(super) fn ask_sprite(&mut self, ask: SpriteAsk) {
        let draws = self.render_context.is_some() || self.offscreen.is_some();
        if draws && self.hud.egui_renderer.is_some() {
            self.hud.captured.ask(ask);
        } else {
            self.hud.captured.refuse(ask.name, NO_FRAME);
            self.hear_sprites();
        }
    }

    /// A script's `forget_sprite`: a captured sprite goes, and one read
    /// from a file is read again when next drawn.
    pub(super) fn forget_sprite(&mut self, name: &str) {
        let renderer = self.hud.egui_renderer.as_mut();
        let captured = self.hud.captured.forget(name, renderer);
        let file = self.hud.textures.remove(name).is_some();
        if !(captured || file) {
            tracing::debug!(target: "player", "forget_sprite: no sprite '{name}' to forget");
        }
    }

    /// Build the capture's pass at a scene's entry when a loaded script may
    /// call `capture_to_sprite`: made on the first capture, it held that
    /// frame 150 ms in a debug build (the shader and pipeline).
    pub(super) fn prepare_sprite_captures(&mut self) {
        if !self.core.script.any_may_call("capture_to_sprite") {
            return;
        }
        let device = match (&self.render_context, self.offscreen) {
            (Some(context), _) => &context.device,
            (None, Some(gpu)) => &gpu.device,
            (None, None) => return,
        };
        self.hud.captured.prepare(device);
    }

    /// The captures taken this frame (or refused), as events for scripts'
    /// `on_event` the next frame, the first that can draw them.
    pub(super) fn hear_sprites(&mut self) {
        for done in self.hud.captured.take_done() {
            match &done.result {
                Ok((w, h)) => tracing::debug!(
                    target: "player",
                    "[sprite] '{}' captured ({w}x{h})",
                    done.name
                ),
                Err(why) => tracing::warn!(
                    target: "player",
                    "[sprite] '{}' not captured: {why}",
                    done.name
                ),
            }
            self.core.events.push(done.event());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_side_left_out_keeps_the_frames_shape() {
        let frame = (1920, 1080);
        assert_eq!(sprite_size(frame, Some(320), Some(180), 8192), (320, 180));
        assert_eq!(sprite_size(frame, Some(320), None, 8192), (320, 180));
        assert_eq!(sprite_size(frame, None, Some(90), 8192), (160, 90));
        assert_eq!(sprite_size(frame, None, None, 8192), (1920, 1080));
        // Asked for a squashed one: as asked
        assert_eq!(sprite_size(frame, Some(100), Some(100), 8192), (100, 100));
        // Held to the device
        assert_eq!(sprite_size(frame, Some(20000), None, 8192).0, 8192);
    }

    #[test]
    fn a_small_sprite_takes_enough_taps_to_cover_its_pixels() {
        assert_eq!(taps(1920, 1920), 1);
        assert_eq!(taps(1920, 960), 1);
        assert_eq!(taps(1920, 320), 3);
        assert_eq!(taps(1920, 10), MAX_TAPS);
        // Larger than the frame: one tap
        assert_eq!(taps(320, 1920), 1);
    }

    #[test]
    fn a_name_asked_twice_in_a_frame_is_one_capture() {
        let mut sprites = CapturedSprites::default();
        let ask = |w| SpriteAsk {
            name: "thumb".into(),
            ui: true,
            width: Some(w),
            height: None,
        };
        sprites.ask(ask(64));
        sprites.ask(ask(32));
        assert_eq!(sprites.asks, vec![ask(32)]);
        assert!(sprites.knows("thumb"));
        assert!(sprites.forget("thumb", None));
        assert!(!sprites.knows("thumb"));
        assert!(!sprites.forget("thumb", None));
    }

    #[test]
    fn the_event_carries_the_size_or_the_reason() {
        let taken = SpriteDone {
            name: "thumb".into(),
            result: Ok((320, 180)),
        };
        let GameEvent::Custom { name, data } = taken.event() else {
            panic!("a custom event")
        };
        assert_eq!(name, SPRITE_CAPTURED);
        assert_eq!(data["name"].as_str(), Some("thumb"));
        assert_eq!(data["width"].as_integer(), Some(320));
        assert_eq!(data["height"].as_integer(), Some(180));
        let refused = SpriteDone {
            name: "thumb".into(),
            result: Err(NO_FRAME.into()),
        };
        let GameEvent::Custom { name, data } = refused.event() else {
            panic!("a custom event")
        };
        assert_eq!(name, SPRITE_CAPTURE_FAILED);
        assert_eq!(data["error"].as_str(), Some(NO_FRAME));
    }
}
