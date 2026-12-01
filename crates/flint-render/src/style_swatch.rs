//! A style for the kernel's tests (#1915, ADR 0143 decision 4; the
//! `test-support` Cargo feature, beside `feature_swatch`): what the style
//! frame's own tests draw with now that the built-in families leave it,
//! one package at a time. It has one of each thing a descriptor can carry
//! (a param, an option, a colour and a per-entity component) and a pass
//! that keeps a history target, so a frame test needs no real family.
//!
//! The pass lays its tint over the input, `amount` of the way (`mode`
//! `mix`) or added (`add`), and `trail` of last frame's result over that,
//! read from its `style_swatch.past` target, which it fills each frame.
//!
//! ```ignore
//! let mut styles = flint_render::stylize::StyleRegistry::new();
//! styles.register(&flint_render::style_swatch::STYLE).unwrap();
//! ```

#![allow(clippy::disallowed_methods)] // a test helper's own few objects (#1091)

use crate::stylize::kit;
use crate::stylize::{
    StyleDescriptor, StyleDevice, StyleFrame, StyleInput, StyleOption, StyleParam, StylePass,
    StyleStage,
};
use bytemuck::{Pod, Zeroable};

/// The style's name, as a scene's `[post_process.styles.style_swatch]`
/// and `--style style_swatch` write it.
pub const NAME: &str = "style_swatch";

/// Its per-entity component.
pub const COMPONENT: &str = "style_swatch_style";

/// Its history target, kept between frames in `StyleTargets`.
pub const PAST: &str = "style_swatch.past";

const MODES: &[&str] = &["mix", "add"];

/// The kernel's styles with the swatch and its HDR and glyph siblings
/// ([`HDR`], [`GLYPH`]) registered after them, as a game's styles: what a
/// frame test reads a style's table against.
pub fn registry() -> crate::stylize::StyleRegistry {
    let mut styles = crate::stylize::StyleRegistry::new();
    styles.register(&STYLE).expect("the swatch's name is free");
    styles
        .register(&HDR)
        .expect("the HDR swatch's name is free");
    styles
        .register(&GLYPH)
        .expect("the glyph swatch's name is free");
    styles
}

/// The glyph swatch's name: a per-entity display style with a glyph
/// style's settings, as ASCII was for these tests until it left for its
/// package (#1982).
pub const GLYPH_NAME: &str = "glyph_swatch";

/// The glyph swatch (#1982): ASCII's settings the frame's tests read (a
/// whole-number `cell`, a `tint` colour, `glow`, `edges`, `ink`, and the
/// `font`, `ramp`, `color`, `palette`, `ground`, `scope` and `grid`
/// options, with ASCII's ranges and choices), a per-entity component
/// (`glyph_swatch_style`), ASCII's mask rule (only while `edges` are on or
/// another style's entity is styled), and its own blend. It draws with the
/// swatch's pass: the frame's tests read its settings, not its pixels.
pub static GLYPH: StyleDescriptor =
    StyleDescriptor::new(GLYPH_NAME, "Glyph swatch", StyleStage::Display, create)
        .params(&[
            StyleParam::new("cell", 8.0, 4.0..=32.0)
                .label("Cell size (pt)")
                .help("Cell width in points")
                .integer(),
            StyleParam::new("ink", 1.0, 0.0..=2.0)
                .label("Ink")
                .help("Multiplies the glyph colour"),
            StyleParam::new("tint_r", 0.35, 0.0..=1.0)
                .label("Tint")
                .help("The ink for colour mode tint")
                .when("color", &["tint"]),
            StyleParam::new("tint_g", 1.0, 0.0..=1.0),
            StyleParam::new("tint_b", 0.45, 0.0..=1.0),
            StyleParam::new("glow", 0.0, 0.0..=2.0)
                .label("Glow")
                .help("A halo around bright glyphs"),
            StyleParam::new("edges", 1.0, 0.0..=1.0)
                .label("Edges")
                .help("Line glyphs along silhouettes and styled outlines; 0 = off"),
        ])
        .options(&[
            StyleOption::new("font", "builtin", &[])
                .label("Font")
                .help("builtin, or a glyph set"),
            StyleOption::new("ramp", "", &[])
                .label("Ramp")
                .help("The font's ramp"),
            StyleOption::new(
                "color",
                "source",
                &["source", "tint", "raw", "mono", "palette"],
            )
            .label("Colour mode")
            .help("source, tint, raw, mono or palette"),
            StyleOption::new("palette", "phosphor", crate::palette::BUILTIN_PALETTES)
                .discovered(crate::palette::palette_choices)
                .label("Palette")
                .help("For colour mode palette")
                .when("color", &["palette"]),
            StyleOption::new("ground", "dim", &["dim", "black", "inverse"])
                .label("Ground")
                .help("Behind the glyphs"),
            StyleOption::new("scope", "screen", &["screen", "entities"])
                .label("Scope")
                .help("screen: the whole frame; entities: only glyph_swatch_style entities"),
            StyleOption::new("grid", "screen", &["screen", "object"])
                .label("Grid")
                .help("screen: one grid; object: cells pinned to each styled entity"),
        ])
        .uses_mask(crate::stylize::MaskUse::When(glyph_reads_mask))
        .component(GLYPH_COMPONENT)
        .blends_itself()
        .default_order(2.0);

/// The glyph swatch's component.
pub const GLYPH_COMPONENT: &str = "glyph_swatch_style";

/// ASCII's mask rule (#350): its outlines need the mask while `edges` are
/// on, and the cut against another style's entity always does.
fn glyph_reads_mask(
    config: &crate::postprocess::PostProcessConfig,
    ids: &crate::style_mask::StyleIds,
) -> bool {
    !ids.is_empty()
        && (GLYPH.param(config, "edges") > 0.0
            || ids
                .iter()
                .any(|(id, _)| ids.variant(id).is_some_and(|v| v.style != GLYPH.name)))
}

/// The HDR swatch's name: a whole-frame style of the HDR stage, with no
/// component and no mask, as Kuwahara was for these tests until it left
/// for its package (#1957).
pub const HDR_NAME: &str = "hdr_swatch";

/// The HDR swatch (#1957): whole-frame only, at the HDR stage, so it
/// yields, can feed bloom and chains before the display stage. Its params
/// are an integer `radius` and a `sharpness`, as a filter's would be. It
/// draws with the swatch's pass.
pub static HDR: StyleDescriptor =
    StyleDescriptor::new(HDR_NAME, "HDR swatch", StyleStage::Hdr, create)
        .params(&[
            StyleParam::new("radius", 4.0, 1.0..=8.0)
                .label("Radius (px)")
                .help("A reach in pixels")
                .integer(),
            StyleParam::new("sharpness", 8.0, 1.0..=16.0)
                .label("Sharpness")
                .help("A strength"),
            StyleParam::new("anisotropy", 1.0, 0.0..=2.0)
                .label("Anisotropy")
                .help("A stretch"),
        ])
        // Two old flat keys, as a style package's (ADR 0143 decision 4)
        .legacy_keys(&[
            ("hdr_swatch_enabled", "enabled"),
            ("hdr_swatch_radius", "radius"),
        ]);

/// The swatch style.
pub static STYLE: StyleDescriptor =
    StyleDescriptor::new(NAME, "Swatch", StyleStage::Display, create)
        .params(&[
            StyleParam::new("amount", 0.5, 0.0..=1.0)
                .label("Amount")
                .help("How far toward the tint"),
            StyleParam::new("trail", 0.0, 0.0..=1.0)
                .label("Trail")
                .help("How much of last frame's result lies over this one's"),
            StyleParam::new("tint_r", 1.0, 0.0..=1.0).label("Tint"),
            StyleParam::new("tint_g", 0.0, 0.0..=1.0),
            StyleParam::new("tint_b", 1.0, 0.0..=1.0),
        ])
        .options(&[StyleOption::new("mode", "mix", MODES)])
        .component(COMPONENT);

const WGSL: &str = r#"
struct SwatchUniforms {
    tint: vec4<f32>,
    // amount, trail, mode (0 mix, 1 add), unused
    knobs: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: SwatchUniforms;
@group(1) @binding(0) var input_texture: texture_2d<f32>;
@group(1) @binding(1) var input_sampler: sampler;
@group(2) @binding(0) var past_texture: texture_2d<f32>;
@group(2) @binding(1) var past_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VertexOutput {
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    var out: VertexOutput;
    out.position = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2<f32>(uv.x, 1.0 - uv.y);
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let src = textureSample(input_texture, input_sampler, in.uv);
    let past = textureSample(past_texture, past_sampler, in.uv);
    var rgb = mix(src.rgb, u.tint.rgb, u.knobs.x);
    if (u.knobs.z > 0.5) {
        rgb = src.rgb + u.tint.rgb * u.knobs.x;
    }
    return vec4<f32>(mix(rgb, past.rgb, u.knobs.y), src.a);
}
"#;

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct SwatchUniforms {
    tint: [f32; 4],
    knobs: [f32; 4],
}

struct Swatch {
    pipeline: std::sync::Arc<wgpu::RenderPipeline>,
    uniforms: crate::gpu_counts::CountedBuffer,
    uniform_bgl: wgpu::BindGroupLayout,
    sampled_bgl: wgpu::BindGroupLayout,
}

fn create(d: &StyleDevice) -> Box<dyn StylePass> {
    let device = d.device;
    let uniform_bgl = kit::uniform_layout(device, "Swatch Uniform BGL");
    let sampled_bgl = kit::sampled_layout(device, "Swatch Sampled BGL");
    Box::new(Swatch {
        pipeline: kit::fullscreen_pipeline(
            device,
            "Swatch Pipeline",
            &kit::shader(device, "Swatch Shader", WGSL),
            &[&uniform_bgl, &sampled_bgl, &sampled_bgl],
            d.format,
        ),
        uniforms: kit::uniform_buffer::<SwatchUniforms>(device, "Swatch Uniforms"),
        uniform_bgl,
        sampled_bgl,
    })
}

impl StylePass for Swatch {
    fn encode(
        &self,
        frame: &StyleFrame<'_>,
        encoder: &mut wgpu::CommandEncoder,
        input: &StyleInput<'_>,
        output: &wgpu::TextureView,
    ) {
        let tint = frame.color("tint");
        let add = frame.option("mode") == "add";
        let uniforms = SwatchUniforms {
            tint: [tint[0], tint[1], tint[2], 1.0],
            knobs: [
                frame.param("amount"),
                frame.param("trail"),
                if add { 1.0 } else { 0.0 },
                0.0,
            ],
        };
        frame
            .queue
            .write_buffer(&self.uniforms, 0, bytemuck::cast_slice(&[uniforms]));
        let past = frame.target(PAST, frame.format);
        let now = frame.target("style_swatch.now", frame.format);
        let groups = [
            &*frame.uniform("Swatch Uniform BG", &self.uniform_bgl, &self.uniforms),
            &*frame.sampled_input("Swatch Input BG", &self.sampled_bgl, input),
            &*frame.sampled("Swatch Past BG", &self.sampled_bgl, &past.view),
        ];
        kit::fullscreen_pass(encoder, "Swatch Pass", output, &self.pipeline, &groups);
        // The result again, kept as next frame's past
        kit::fullscreen_pass(encoder, "Swatch Keep", &now.view, &self.pipeline, &groups);
        encoder.copy_texture_to_texture(
            now.texture.as_image_copy(),
            past.texture.as_image_copy(),
            wgpu::Extent3d {
                width: past.width,
                height: past.height,
                depth_or_array_layers: 1,
            },
        );
    }

    fn keeps_history(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The swatch is a style like a family's: read from a table with its
    /// param, option and colour, switched on per entity by its component,
    /// built and drawn by the frame, and holding its history target.
    #[test]
    fn the_swatch_reads_its_table_and_draws_with_its_history_target() {
        let styles = registry();
        let tables: std::collections::BTreeMap<String, toml::Table> = toml::from_str(
            "[style_swatch]\namount = 0.25\nmode = \"add\"\ntint = [0.0, 1.0, 0.0]\n",
        )
        .unwrap();
        let (settings, warnings) = crate::stylize::StyleSettings::from_tables(&tables, &styles);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(settings.param(NAME, "amount"), Some(0.25));
        assert_eq!(settings.option(NAME, "mode"), Some("add"));
        assert_eq!(settings.param(NAME, "tint_g"), Some(1.0));
        assert_eq!(styles.find(NAME).unwrap().component, Some(COMPONENT));

        let Some(gpu) = crate::shared_gpu::lease() else {
            crate::gpu_select::skip_without_gpu("no GPU adapter");
            return;
        };
        let ctx = gpu.gpu;
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut renderer = crate::SceneRenderer::new_headless(
            &ctx.device,
            &ctx.queue,
            format,
            32,
            32,
            crate::RendererConfig {
                styles: Some(styles),
                ..Default::default()
            },
        );
        let mut config = renderer.post_process_config().clone();
        config.styles = settings;
        renderer.set_post_process_config(config);
        renderer.ensure_style_resources(&ctx.device);
        assert!(renderer.style_built(NAME));
        let target = |usage| {
            ctx.device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 32,
                    height: 32,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: if usage == 0 {
                    format
                } else {
                    wgpu::TextureFormat::Depth32Float
                },
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let color = target(0).create_view(&Default::default());
        let depth = target(1).create_view(&Default::default());
        let world = flint_ecs::FlintWorld::new();
        for _ in 0..2 {
            renderer.prepare(&ctx.device, &ctx.queue, &world, &Default::default());
            renderer.render_to(
                &ctx.device,
                &ctx.queue,
                &depth,
                &crate::Camera::default(),
                &color,
            );
        }
        let _ = crate::wait_for_gpu(&ctx.device);
        let names: Vec<&str> = renderer
            .style_target_entries()
            .iter()
            .map(|t| t.name)
            .collect();
        assert!(names.contains(&PAST), "{names:?}");
    }
}
