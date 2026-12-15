//! Procedural sky pipeline — gradient, sun disc, stars, FBM clouds, and the
//! sky seen from space ([`SpaceParams`]): stars all round, nebulae, a
//! galaxy's band and a ringed planet lit by the scene's sun.
//!
//! Drawn as a fullscreen triangle at the far plane (same trick as the
//! texture skybox, which it replaces when a `sky` component is present).
//! All parameters live in one uniform block interpolated per frame by a
//! game-side time-of-day controller — sunrise blends to noon to starfield
//! continuously.

use crate::gpu_counts::CountedDevice;
use crate::TrustedShader;
use bytemuck::{Pod, Zeroable};

/// Uniform block — layout must match `SkyUniforms` in sky_shader.wgsl.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct SkyUniformsGpu {
    pub inv_view_proj: [[f32; 4]; 4],
    pub sun_dir: [f32; 3],
    pub sun_disc_size: f32,
    pub sun_color: [f32; 4],
    pub zenith_color: [f32; 4],
    pub horizon_color: [f32; 4],
    pub haze_color: [f32; 4],
    pub cloud_tint: [f32; 4],
    pub sun_glow: f32,
    pub star_opacity: f32,
    pub cloud_coverage: f32,
    pub cloud_density: f32,
    pub cloud_scale: f32,
    pub cloud_drift_x: f32,
    pub cloud_drift_y: f32,
    pub time: f32,
    /// x stars all round (0/1), y the cell threshold, z the core's radius,
    /// w twinkle.
    pub star_params: [f32; 4],
    /// x how far stars take a temperature's colour.
    pub star_tint: [f32; 4],
    pub nebula_color: [f32; 4],
    /// rgb, a = the noise's scale.
    pub nebula_color_b: [f32; 4],
    pub nebula_offset: [f32; 4],
    pub galaxy_color: [f32; 4],
    /// xyz the band's pole, w its width.
    pub galaxy_axis: [f32; 4],
    /// xyz toward the planet, w its angular radius (0 none).
    pub planet_dir: [f32; 4],
    /// xyz its pole, w its bands.
    pub planet_axis: [f32; 4],
    pub planet_color: [f32; 4],
    pub planet_band_color: [f32; 4],
    pub planet_atmosphere: [f32; 4],
    pub planet_ring_color: [f32; 4],
    /// x inner, y outer radius, in planet radii.
    pub planet_ring: [f32; 4],
}

/// The star cells' threshold at density 1 and their core's radius at size
/// 1: the shader's constants before either was a field, kept bit for bit
/// when a scene leaves both alone.
const STAR_THRESHOLD: f32 = 0.982;
const STAR_RADIUS: f32 = 0.0035;

/// CPU-side mirror of the `sky` component (minus sun, which is copied from
/// the scene's first directional light so disc and lighting always agree).
#[derive(Debug, Clone, PartialEq)]
pub struct SkyParams {
    pub zenith_color: [f32; 4],
    pub horizon_color: [f32; 4],
    pub haze_color: [f32; 4],
    pub cloud_tint: [f32; 4],
    pub sun_disc_size: f32,
    pub sun_glow: f32,
    pub star_opacity: f32,
    pub cloud_coverage: f32,
    pub cloud_density: f32,
    pub cloud_scale: f32,
    pub cloud_drift_x: f32,
    pub cloud_drift_y: f32,
    /// Optional hemisphere ambient override (rgb + intensity in alpha).
    pub ambient_sky: Option<[f32; 4]>,
    pub ambient_ground: Option<[f32; 4]>,
    /// The sky seen from space: stars, nebulae, a galaxy's band, a planet.
    pub space: SpaceParams,
}

/// The `sky` component's fields for a sky with no ground under it. Every
/// default leaves the frame as it was before they existed.
#[derive(Debug, Clone, PartialEq)]
pub struct SpaceParams {
    /// Stars below the horizon too, with no fade toward it, in two layers.
    pub stars_everywhere: bool,
    /// How many stars, 1 as before.
    pub star_density: f32,
    /// Their size, 1 as before.
    pub star_size: f32,
    /// How much they twinkle: 1 as under air, 0 steady.
    pub star_twinkle: f32,
    /// How far they take a temperature's colour, 0 white.
    pub star_color: f32,
    /// rgb and strength (0 none).
    pub nebula_color: [f32; 4],
    pub nebula_color_b: [f32; 4],
    pub nebula_scale: f32,
    pub nebula_offset: [f32; 3],
    /// rgb and strength (0 none).
    pub galaxy_color: [f32; 4],
    pub galaxy_axis: [f32; 3],
    pub galaxy_width: f32,
    pub planet_direction: [f32; 3],
    /// Angular radius in radians (0 none).
    pub planet_size: f32,
    pub planet_axis: [f32; 3],
    pub planet_bands: f32,
    pub planet_color: [f32; 4],
    pub planet_band_color: [f32; 4],
    pub planet_atmosphere: [f32; 4],
    pub planet_ring_color: [f32; 4],
    pub planet_ring_inner: f32,
    pub planet_ring_outer: f32,
}

impl Default for SpaceParams {
    fn default() -> Self {
        Self {
            stars_everywhere: false,
            star_density: 1.0,
            star_size: 1.0,
            star_twinkle: 1.0,
            star_color: 0.0,
            nebula_color: [0.35, 0.12, 0.45, 0.0],
            nebula_color_b: [0.08, 0.28, 0.42, 1.0],
            nebula_scale: 1.6,
            nebula_offset: [0.0; 3],
            galaxy_color: [0.55, 0.58, 0.70, 0.0],
            galaxy_axis: [0.0, 1.0, 0.0],
            galaxy_width: 0.22,
            planet_direction: [0.0, 0.3, -1.0],
            planet_size: 0.0,
            planet_axis: [0.0, 1.0, 0.0],
            planet_bands: 7.0,
            planet_color: [0.78, 0.62, 0.44, 1.0],
            planet_band_color: [0.52, 0.34, 0.24, 0.8],
            planet_atmosphere: [0.45, 0.62, 1.0, 0.0],
            planet_ring_color: [0.80, 0.74, 0.62, 0.0],
            planet_ring_inner: 1.35,
            planet_ring_outer: 2.3,
        }
    }
}

fn unit(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-6 {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        fallback
    }
}

impl SpaceParams {
    fn from_component(view: &flint_ecs::ComponentView<'_>) -> Self {
        let d = Self::default();
        let f = |name: &str, dv: f32| view.f32(name, dv);
        let c = |name: &str, dv: [f32; 4]| view.color(name, dv);
        let inner = f("planet_ring_inner", d.planet_ring_inner).max(1.0);
        Self {
            stars_everywhere: view.bool("stars_everywhere", d.stars_everywhere),
            star_density: f("star_density", d.star_density).clamp(0.0, 8.0),
            star_size: f("star_size", d.star_size).clamp(0.05, 8.0),
            star_twinkle: f("star_twinkle", d.star_twinkle).clamp(0.0, 1.0),
            star_color: f("star_color", d.star_color).clamp(0.0, 1.0),
            nebula_color: c("nebula_color", d.nebula_color),
            nebula_color_b: c("nebula_color_b", d.nebula_color_b),
            nebula_scale: f("nebula_scale", d.nebula_scale).clamp(0.05, 32.0),
            nebula_offset: view.vec3("nebula_offset", d.nebula_offset),
            galaxy_color: c("galaxy_color", d.galaxy_color),
            galaxy_axis: unit(view.vec3("galaxy_axis", d.galaxy_axis), d.galaxy_axis),
            galaxy_width: f("galaxy_width", d.galaxy_width).clamp(0.01, 2.0),
            planet_direction: unit(
                view.vec3("planet_direction", d.planet_direction),
                [0.0, 0.0, -1.0],
            ),
            planet_size: f("planet_size", d.planet_size).clamp(0.0, 1.5),
            planet_axis: unit(view.vec3("planet_axis", d.planet_axis), d.planet_axis),
            planet_bands: f("planet_bands", d.planet_bands).clamp(0.0, 64.0),
            planet_color: c("planet_color", d.planet_color),
            planet_band_color: c("planet_band_color", d.planet_band_color),
            planet_atmosphere: c("planet_atmosphere", d.planet_atmosphere),
            planet_ring_color: c("planet_ring_color", d.planet_ring_color),
            planet_ring_inner: inner,
            planet_ring_outer: f("planet_ring_outer", d.planet_ring_outer).max(inner),
        }
    }

    /// Its rows of the uniform block, `[star_params ..= planet_ring]`. The
    /// defaults' threshold and radius are the constants the shader held, so
    /// a sky that sets none of these draws the bytes it did.
    pub(crate) fn rows(&self) -> [[f32; 4]; 14] {
        let threshold = if self.star_density == 1.0 {
            STAR_THRESHOLD
        } else {
            1.0 - (1.0 - STAR_THRESHOLD) * self.star_density
        };
        let radius = if self.star_size == 1.0 {
            STAR_RADIUS
        } else {
            STAR_RADIUS * self.star_size
        };
        let v4 = |v: [f32; 3], w: f32| [v[0], v[1], v[2], w];
        let rgb = |c: [f32; 4], a: f32| [c[0], c[1], c[2], a];
        [
            [
                if self.stars_everywhere { 1.0 } else { 0.0 },
                threshold,
                radius,
                self.star_twinkle,
            ],
            [self.star_color, 0.0, 0.0, 0.0],
            self.nebula_color,
            rgb(self.nebula_color_b, self.nebula_scale),
            v4(self.nebula_offset, 0.0),
            self.galaxy_color,
            v4(self.galaxy_axis, self.galaxy_width),
            v4(self.planet_direction, self.planet_size),
            v4(self.planet_axis, self.planet_bands),
            self.planet_color,
            self.planet_band_color,
            self.planet_atmosphere,
            self.planet_ring_color,
            [self.planet_ring_inner, self.planet_ring_outer, 0.0, 0.0],
        ]
    }
}

impl Default for SkyParams {
    fn default() -> Self {
        Self {
            zenith_color: [0.12, 0.34, 0.72, 1.0],
            horizon_color: [0.55, 0.76, 0.92, 1.0],
            haze_color: [0.85, 0.92, 0.98, 0.6],
            cloud_tint: [1.0, 1.0, 1.0, 0.85],
            sun_disc_size: 0.035,
            sun_glow: 1.0,
            star_opacity: 0.0,
            cloud_coverage: 0.35,
            cloud_density: 0.25,
            cloud_scale: 0.9,
            cloud_drift_x: 0.004,
            cloud_drift_y: 0.0015,
            ambient_sky: None,
            ambient_ground: None,
            space: SpaceParams::default(),
        }
    }
}

impl SkyParams {
    /// Read a `sky` component through the typed view (ADR 0115): a wrong
    /// type reads as the default and is reported once.
    pub fn from_component(view: &flint_ecs::ComponentView<'_>) -> Self {
        let d = Self::default();
        let f = |name: &str, dv: f32| view.f32(name, dv);
        let c = |name: &str, dv: [f32; 4]| view.color(name, dv);
        Self {
            zenith_color: c("zenith_color", d.zenith_color),
            horizon_color: c("horizon_color", d.horizon_color),
            haze_color: c("haze_color", d.haze_color),
            cloud_tint: c("cloud_tint", d.cloud_tint),
            sun_disc_size: f("sun_disc_size", d.sun_disc_size).clamp(0.001, 0.5),
            sun_glow: f("sun_glow", d.sun_glow).max(0.0),
            star_opacity: f("star_opacity", d.star_opacity).clamp(0.0, 1.0),
            cloud_coverage: f("cloud_coverage", d.cloud_coverage).clamp(0.0, 1.0),
            cloud_density: f("cloud_density", d.cloud_density).clamp(0.0, 1.0),
            cloud_scale: f("cloud_scale", d.cloud_scale).max(0.01),
            cloud_drift_x: f("cloud_drift_x", d.cloud_drift_x),
            cloud_drift_y: f("cloud_drift_y", d.cloud_drift_y),
            ambient_sky: view.opt_color("ambient_sky"),
            ambient_ground: view.opt_color("ambient_ground"),
            space: SpaceParams::from_component(view),
        }
    }
}

/// The procedural sky pipeline.
pub struct SkyPipeline {
    pub pipeline: wgpu::RenderPipeline,
    pub uniform_bind_group_layout: wgpu::BindGroupLayout,
}

impl SkyPipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, sample_count: u32) -> Self {
        let shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Sky Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("sky_shader.wgsl").into()),
        });

        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
                label: Some("Sky Uniform Bind Group Layout"),
            });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Sky Pipeline Layout"),
            bind_group_layouts: &[Some(&uniform_bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
            label: Some("Sky Render Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_sky"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_sky"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: sample_count,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });

        Self {
            pipeline,
            uniform_bind_group_layout,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_struct_matches_wgsl_layout() {
        // mat4(64) + sun_dir+size(16) + 5 colors(80) + 8 f32(32) = 192,
        // then the space rows: 14 vec4 (224)
        assert_eq!(std::mem::size_of::<SkyUniformsGpu>(), 416);
        assert_eq!(416 % 16, 0);
        assert_eq!(SpaceParams::default().rows().len() * 16, 416 - 192);
    }

    /// A sky that sets no space field hands the shader the constants it
    /// held before they were fields, and every switch off.
    #[test]
    fn the_default_space_rows_are_the_old_constants_and_all_off() {
        let rows = SpaceParams::default().rows();
        assert_eq!(rows[0], [0.0, 0.982, 0.0035, 1.0]);
        assert_eq!(rows[1][0], 0.0, "star colour");
        assert_eq!(rows[2][3], 0.0, "nebula strength");
        assert_eq!(rows[5][3], 0.0, "galaxy strength");
        assert_eq!(rows[7][3], 0.0, "planet size");
        assert_eq!(rows[12][3], 0.0, "ring opacity");
    }

    /// Twice the density is twice the cells over the threshold.
    #[test]
    fn star_density_scales_the_share_of_cells_with_a_star() {
        let dense = SpaceParams {
            star_density: 2.0,
            ..Default::default()
        };
        let share = 1.0 - dense.rows()[0][1];
        assert!((share - 0.036).abs() < 1e-6, "{share}");
    }

    /// The WGSL struct lists the rows in the order `rows` gives them.
    #[test]
    fn the_wgsl_struct_lists_the_space_rows_in_order() {
        let wgsl = include_str!("sky_shader.wgsl");
        let names = [
            "star_params",
            "star_tint",
            "nebula_color",
            "nebula_color_b",
            "nebula_offset",
            "galaxy_color",
            "galaxy_axis",
            "planet_dir",
            "planet_axis",
            "planet_color",
            "planet_band_color",
            "planet_atmosphere",
            "planet_ring_color",
            "planet_ring",
        ];
        let mut at = wgsl
            .find("    time: f32,")
            .expect("the struct's last old field");
        for name in names {
            let field = format!("    {name}: vec4<f32>,");
            let found = wgsl[at..]
                .find(&field)
                .unwrap_or_else(|| panic!("{name} out of order"));
            at += found + field.len();
        }
        assert!(wgsl[at..].trim_start().starts_with("//") || wgsl[at..].contains("};"));
    }
}
