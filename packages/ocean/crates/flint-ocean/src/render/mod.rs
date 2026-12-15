//! The ocean package's render half (#1741, ADR 0141): the sea and a game's
//! lakes and rivers as [`OceanFeature`], a render feature on flint-render's
//! seam. It was flint-render's `WaterRenderer` (ADR 0118, #736) with its
//! pipelines in `ScenePipelines`; behind the crate's `render` feature, which
//! its `player` part turns on, so a game with `ocean = false` links no
//! ocean pipeline and its renderer names none.
//!
//! What it keeps: the ocean's uniforms and transform, the wave spectrum and
//! look a scene's `ocean` gives, the contact-foam hulls, the water bodies
//! (ADR 0094) and the refraction grab the water reads (an opaque-scene
//! copy, kept per view in [`OceanGrab`] so a comic panel has its own).
//!
//! Where it draws, each where the core drew it before:
//!
//! | place | what |
//! |---|---|
//! | `prepare` | the scene's `ocean`, `ocean_contact`, `water_body` and `water_underside` read; the grab asked for while any water draws |
//! | `camera` | the grab's copies made at the view's size; the frame's uniforms (the waves on the look clock, the sky's colours) |
//! | `Place::Grab` ("Ocean Grab Blit") | the opaque scene's colour and depth copied for the refraction |
//! | `Scene(Water(10))` ("Water") | the sea, then the bodies, opaque and depth-written; with no sea, a `water_underside`: the surface at `[environment] water_surface` seen from below when the eye is under it ([`underside`], #2319) |
//!
//! Its input is [`OceanInput`] (the hulls' velocities a host knows, and a
//! tint), which the package's subsystem lends, and the deprecated render
//! mode a host drew (`flint_render::render_mode::RenderMode`), which tints
//! the sea for modes 2 and 5. A kept frame writes them as its `ocean`
//! section; a capture made before #1741 has them as `inputs.json`'s
//! `ocean_tint` and `contact_velocities`, which it reads as they were.

pub mod body;
pub mod pipeline;
pub mod underside;

use crate::look::{OceanTint, OceanVisuals};
use crate::OceanInput;
use body::{GpuWaterBody, WaterBodyUniformsGpu};
use flint_ecs::FlintWorld;
use flint_geometry::water_body::{WaterBodyLook, WaterBodyMesh};
use flint_render::feature::*;
use flint_render::frame_replay::OceanTintState;
use flint_render::gpu_counts::{CountedBuffer, CountedDevice, CountedQueue};
use flint_render::render_mode::RenderMode;
use pipeline::{ContactHullGpu, OceanPipeline, OceanUniformsGpu, MAX_CONTACTS};
use std::sync::{Arc, Mutex};
use underside::Look as UndersideLook;
use underside::{UndersidePipeline, UndersideUniformsGpu};

/// Its places: the water band, and the grab before it.
static PLACES: [PlaceAt; 2] = [
    PlaceAt {
        place: Place::Scene(Band::Water(10)),
        label: "Water",
    },
    PlaceAt {
        place: Place::Grab,
        label: "Ocean Grab Blit",
    },
];

/// The target ids its grab copies go by in a frame's description.
pub const GRAB_COLOR: &str = "ocean_grab_color";
pub const GRAB_DEPTH: &str = "ocean_grab_depth";

/// The sea's and the bodies' GPU resources and what the scene says about
/// them: the ocean package's render feature.
pub struct OceanFeature {
    /// The pipelines at the scene's sample count; `None` when the shader
    /// failed on this device (no ocean rather than a crashed renderer).
    pipeline: Option<Arc<OceanPipeline>>,
    uniform_buffer: Option<CountedBuffer>,
    uniform_bind_group: Option<wgpu::BindGroup>,
    transform_buffer: Option<CountedBuffer>,
    transform_bind_group: Option<wgpu::BindGroup>,
    /// The sea's own body block (group 1, binding 1): its colours, full
    /// waves, no flow (ADR 0094).
    sea_body_buffer: Option<CountedBuffer>,
    /// Water bodies a game set at run time, by its id (ADR 0094).
    bodies: std::collections::BTreeMap<String, GpuWaterBody>,
    /// Water bodies from `water_body` components, by entity name, with the
    /// component they were built from (rebuilt only when it changes). `None`
    /// when the component didn't describe a mesh; the warning said why.
    scene_bodies: std::collections::BTreeMap<String, (toml::Value, Option<GpuWaterBody>)>,
    spectrum: Option<flint_geometry::ocean::WaveSpectrum>,
    visuals: OceanVisuals,
    /// The scene has a sea this frame (and its pipeline built).
    ocean_active: bool,
    /// Every `ocean_contact` hull this frame, as drawn, in name order
    /// (#749). `upload` foams round the `MAX_CONTACTS` nearest the camera.
    contacts: Vec<ContactHull>,
    /// Each hull's motion across frames, for the velocity a host didn't
    /// give: by entity, dropped with the hull.
    contact_motion: std::collections::HashMap<flint_core::EntityId, ContactMotion>,
    /// The velocities the host gave this frame ([`OceanInput::contact_velocities`]).
    contact_velocities: std::collections::HashMap<flint_core::EntityId, [f32; 3]>,
    /// The host's tint over the component's this frame (#746): its
    /// [`OceanInput::tint`], else the render mode it drew.
    frame_tint: Option<OceanTint>,
    /// Hulls already warned about being left out, by name.
    contact_warned: std::cell::RefCell<std::collections::BTreeSet<String>>,
    /// Grab pass (refraction): opaque scene color+depth snapshots, at the
    /// view's size.
    grab: OceanGrab,
    grab_dummy_bind_group: Option<wgpu::BindGroup>,
    /// The grab runs this frame: water, the HDR chain, normal shading.
    grab_this_frame: bool,
    /// The camera's near and far planes, which the water linearises the
    /// grabbed depth with.
    camera_near_far: (f32, f32),
    /// The scene's colour format and sample count, for the underside's
    /// pipeline, built the first frame a scene has a surface.
    scene_target: Option<(wgpu::TextureFormat, u32)>,
    /// The surface seen from below (#2319): its pipeline, and its block's
    /// buffer and group 1, made with it.
    underside: Option<(Arc<UndersidePipeline>, CountedBuffer, wgpu::BindGroup)>,
    /// The height of the scene's water surface this frame (the core's
    /// `[environment] water_surface`).
    water_surface: Option<f32>,
    /// The scene's `water_underside`, when it has one.
    underside_look: Option<UndersideLook>,
    /// Said once: a `water_underside` in a scene with no `water_surface`.
    underside_warned: bool,
    /// The underside draws for this camera: under the surface, no sea.
    underside_this_frame: bool,
}

/// The refraction grab at one view's size. A comic panel's view holds its
/// own (the feature's `new_view`) and swaps it in around its draw.
#[derive(Default)]
pub struct OceanGrab {
    color: Option<(wgpu::Texture, wgpu::TextureView)>,
    depth: Option<(wgpu::Texture, wgpu::TextureView)>,
    size: (u32, u32),
    bind_group: Option<wgpu::BindGroup>,
    /// The blit's group over the scene's colour and depth it last copied,
    /// kept while the frame hands the same two views (#960: keyed on the
    /// handles themselves).
    blit: Mutex<Option<(wgpu::TextureView, wgpu::TextureView, wgpu::BindGroup)>>,
}

/// One `ocean_contact` hull as the frame draws it (#749).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ContactHull {
    pub(crate) id: flint_core::EntityId,
    pub(crate) name: String,
    /// The entity's origin in the world, its parents and pose applied.
    pub(crate) position: [f32; 3],
    /// (cos yaw, sin yaw) of its heading on the water.
    pub(crate) heading: [f32; 2],
    /// Half extents in metres, the world scale applied.
    pub(crate) half: [f32; 2],
    /// Its velocity: the host's, or its drawn position differenced.
    pub(crate) velocity: [f32; 3],
}

impl ContactHull {
    fn to_gpu(&self) -> ContactHullGpu {
        ContactHullGpu {
            pose: [
                self.position[0],
                self.position[2],
                self.heading[0],
                self.heading[1],
            ],
            extent: [self.half[0], self.half[1], 0.0, 0.0],
            velocity: [self.velocity[0], self.velocity[1], self.velocity[2], 0.0],
        }
    }
}

/// A hull's last drawn position and smoothed velocity.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ContactMotion {
    time: f64,
    position: [f32; 3],
    velocity: [f32; 3],
}

/// Fastest a hull is taken to move (m/s): a teleport or a scene load would
/// otherwise read as a slam.
const CONTACT_MAX_SPEED: f32 = 5.0;

/// Where a hull with world matrix `m` (column-major) lies on the water: its
/// origin, its heading as (cos yaw, sin yaw), and `half` scaled by the
/// world's scale along its local X and Z.
///
/// The heading is the mean of its local Z axis and its local X axis turned
/// a quarter, each laid flat: exactly the yaw for an upright hull, and the
/// line its footprint follows for one that pitches or rolls. The shader's
/// convention is forward = (sin y, cos y), right = (cos y, -sin y).
pub(crate) fn hull_on_water(m: &[[f32; 4]; 4], half: [f32; 2]) -> ([f32; 3], [f32; 2], [f32; 2]) {
    let x_axis = [m[0][0], m[0][1], m[0][2]];
    let z_axis = [m[2][0], m[2][1], m[2][2]];
    let len = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let (sx, sz) = (len(x_axis), len(z_axis));
    let (ix, iz) = (1.0 / sx.max(1e-6), 1.0 / sz.max(1e-6));
    // Forward on the water: (sin y, cos y)
    let f = [
        z_axis[0] * iz - x_axis[2] * ix,
        z_axis[2] * iz + x_axis[0] * ix,
    ];
    let fl = (f[0] * f[0] + f[1] * f[1]).sqrt();
    let heading = if fl > 1e-6 {
        [f[1] / fl, f[0] / fl]
    } else {
        [1.0, 0.0]
    };
    (
        [m[3][0], m[3][1], m[3][2]],
        heading,
        [(half[0] * sx).max(0.01), (half[1] * sz).max(0.01)],
    )
}

/// What the water's uniforms read from the rest of the frame.
struct WaterFrame {
    /// The wave clock: the frame's look clock.
    time: f64,
    tonemapping: u32,
    /// The sky's colours, which the water reflects when the sky is active.
    sky: SkyColours,
    sky_active: bool,
}

fn identity_matrix() -> [[f32; 4]; 4] {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

impl Default for OceanFeature {
    fn default() -> Self {
        Self::new()
    }
}

impl OceanFeature {
    /// A feature with nothing built yet: what the package's maker makes.
    pub fn new() -> Self {
        Self {
            pipeline: None,
            uniform_buffer: None,
            uniform_bind_group: None,
            transform_buffer: None,
            transform_bind_group: None,
            sea_body_buffer: None,
            bodies: std::collections::BTreeMap::new(),
            scene_bodies: std::collections::BTreeMap::new(),
            spectrum: None,
            visuals: OceanVisuals::default(),
            ocean_active: false,
            contacts: Vec::new(),
            contact_motion: std::collections::HashMap::new(),
            contact_velocities: std::collections::HashMap::new(),
            frame_tint: None,
            contact_warned: Default::default(),
            grab: OceanGrab::default(),
            grab_dummy_bind_group: None,
            grab_this_frame: false,
            camera_near_far: (0.1, 1000.0),
            scene_target: None,
            underside: None,
            water_surface: None,
            underside_look: None,
            underside_warned: false,
            underside_this_frame: false,
        }
    }

    /// The scene's `water_underside` (one a scene: the first found), and a word once
    /// when it has no surface to draw.
    fn extract_underside(&mut self, world: &FlintWorld) {
        let key = crate::components::WATER_UNDERSIDE;
        self.underside_look = world
            .entities_with_component(key)
            .iter()
            .map(|&id| world.view(id, key))
            .find(|view| view.exists())
            .map(|view| UndersideLook::from_component(&view));
        if self.underside_look.is_some() && self.water_surface.is_none() && !self.underside_warned {
            tracing::warn!(
                "water_underside draws the surface at [environment] water_surface, which this scene doesn't set: nothing drawn"
            );
            self.underside_warned = true;
        }
    }

    /// Build the underside's pipeline, block and group the first frame
    /// the scene has a water surface (a dry scene builds none), and again
    /// after a sample-count change took them away.
    fn ensure_underside(&mut self, cx: &PrepareCx<'_>) {
        if self.underside.is_some() || self.transform_bind_group.is_none() {
            return;
        }
        let Some((format, samples)) = self.scene_target else {
            return;
        };
        let (device, layouts) = (cx.device, cx.layouts);
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            flint_render::pipeline_cache::shared(
                device,
                "scene: water underside",
                (format, samples),
                || {
                    UndersidePipeline::new(
                        device,
                        format,
                        layouts.transform,
                        layouts.lights,
                        samples,
                    )
                },
            )
        }))
        .map_err(|_| {
            tracing::warn!("Water underside pipeline creation failed: no surface from below")
        })
        .ok();
        let Some(pipeline) = built else {
            return;
        };
        let buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("Water Underside Uniform Buffer"),
            size: std::mem::size_of::<UndersideUniformsGpu>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
            layout: &pipeline.bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
            label: Some("Water Underside Bind Group"),
        });
        self.underside = Some((pipeline, buffer, group));
    }

    /// The camera's transform and the underside's block, for a camera
    /// under the surface.
    fn upload_underside(&self, cx: &CameraCx<'_>) {
        let (Some((_, buffer, _)), Some(tbuf)) = (&self.underside, &self.transform_buffer) else {
            return;
        };
        let transform = TransformUniforms {
            view_proj: cx.view_proj,
            model: identity_matrix(),
            model_inv_transpose: identity_matrix(),
            camera_pos: cx.camera_pos,
            _pad: 0.0,
        };
        cx.queue
            .write_buffer_counted(tbuf, 0, bytemuck::cast_slice(&[transform]));
        let block = UndersideUniformsGpu {
            sky_zenith: cx.sky.zenith,
            sky_horizon: cx.sky.horizon,
            sky_haze: cx.sky.haze,
            params: [
                cx.tonemapping as f32,
                if cx.sky_active { 1.0 } else { 0.0 },
                underside::half_width(cx.far),
                0.0,
            ],
            look: {
                let l = self.underside_look.unwrap_or_default();
                [l.window, l.ripples, 0.0, 0.0]
            },
        };
        cx.queue
            .write_buffer_counted(buffer, 0, bytemuck::cast_slice(&[block]));
    }

    /// The surface from below: one square round the eye.
    fn draw_underside(
        &self,
        render_pass: &mut wgpu::RenderPass<'_>,
        light_bind_group: &wgpu::BindGroup,
        pick: PipelinePick<'_>,
    ) {
        let (Some((pipeline, _, group)), Some(transform_bg)) =
            (&self.underside, &self.transform_bind_group)
        else {
            return;
        };
        if pick.set(render_pass, &pipeline.pipeline) {
            render_pass.set_bind_group(0, transform_bg, &[]);
            render_pass.set_bind_group(1, group, &[]);
            render_pass.set_bind_group(2, light_bind_group, &[]);
            render_pass.draw(0..6, 0..1);
        }
    }

    /// The maker the package registers (`Registry::render_feature`).
    pub fn make(_: &FeatureCx) -> Box<dyn RenderFeature> {
        Box::new(Self::new())
    }

    /// The ocean's uniform/transform buffers and bind groups, made once
    /// with its first pipeline (later ones, at an MSAA change, have equal
    /// layouts, so the groups stay valid).
    fn make_buffers(
        &mut self,
        device: &wgpu::Device,
        pipeline: &OceanPipeline,
        transform_layout: &wgpu::BindGroupLayout,
    ) {
        let uniform_buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("Ocean Uniform Buffer"),
            size: std::mem::size_of::<OceanUniformsGpu>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sea_body_buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("Ocean Sea Body Buffer"),
            size: std::mem::size_of::<WaterBodyUniformsGpu>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_bind_group = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
            layout: &pipeline.ocean_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: sea_body_buffer.as_entire_binding(),
                },
            ],
            label: Some("Ocean Uniform Bind Group"),
        });

        let transform_buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("Ocean Transform Buffer"),
            size: std::mem::size_of::<TransformUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let transform_bind_group = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
            layout: transform_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: transform_buffer.as_entire_binding(),
            }],
            label: Some("Ocean Transform Bind Group"),
        });
        self.uniform_buffer = Some(uniform_buffer);
        self.uniform_bind_group = Some(uniform_bind_group);
        self.transform_buffer = Some(transform_buffer);
        self.transform_bind_group = Some(transform_bind_group);
        self.sea_body_buffer = Some(sea_body_buffer);
    }

    /// Create the placeholder group-3 bind group (1x1 textures) so the ocean
    /// can always bind group 3 even when the grab pass didn't run.
    fn ensure_grab_dummy(&mut self, device: &wgpu::Device) {
        if self.grab_dummy_bind_group.is_some() {
            return;
        }
        let Some(op) = self.pipeline.clone() else {
            return;
        };
        let dummy_color = pipeline::create_dummy_grab_texture(
            device,
            flint_render::HDR_FORMAT,
            "Ocean Grab Dummy Color",
        );
        let dummy_depth = pipeline::create_dummy_grab_texture(
            device,
            wgpu::TextureFormat::R32Float,
            "Ocean Grab Dummy Depth",
        );
        let cv = dummy_color.create_view(&Default::default());
        let dv = dummy_depth.create_view(&Default::default());
        self.grab_dummy_bind_group = Some(device.create_bind_group_counted(
            &wgpu::BindGroupDescriptor {
                layout: &op.grab_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&cv),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&dv),
                    },
                ],
                label: Some("Ocean Grab Dummy Bind Group"),
            },
        ));
    }

    /// Ensure grab-pass textures + bind groups exist at the given size.
    /// Called only on a frame the grab runs; cheap when size unchanged.
    fn ensure_grab(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.ensure_grab_dummy(device);
        let Some(op) = self.pipeline.clone() else {
            return;
        };

        if self.grab.size == (width, height) && self.grab.bind_group.is_some() {
            return;
        }

        let make = |format: wgpu::TextureFormat, label: &str| {
            let tex = device.create_texture_counted(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT
                    // Copied out by a frame capture (#1085)
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = tex.create_view(&Default::default());
            (tex, view)
        };
        let color = make(flint_render::HDR_FORMAT, "Ocean Grab Color");
        let depth = make(wgpu::TextureFormat::R32Float, "Ocean Grab Depth");

        self.grab.bind_group = Some(
            device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                layout: &op.grab_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&color.1),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&depth.1),
                    },
                ],
                label: Some("Ocean Grab Bind Group"),
            }),
        );
        self.grab.color = Some(color);
        self.grab.depth = Some(depth);
        self.grab.size = (width, height);
    }

    /// Extract the first `ocean` component from the world. The wave spectrum
    /// is regenerated only when simulation params change (cheap: N sin/cos
    /// coefficient sets), so live-tweaking any field takes effect next frame.
    pub(crate) fn extract_ocean(&mut self, world: &FlintWorld, has_pipeline: bool) {
        self.ocean_active = false;
        for &entity_id in world.entities_with_component(crate::components::OCEAN) {
            let view = world.view(entity_id, crate::components::OCEAN);
            if !view.exists() {
                continue;
            }

            let params = flint_geometry::ocean::OceanParams::from_component(&view);
            let needs_regen = self
                .spectrum
                .as_ref()
                .map(|s| s.params != params)
                .unwrap_or(true);
            if needs_regen {
                self.spectrum = Some(flint_geometry::ocean::WaveSpectrum::generate(&params));
            }
            self.visuals = OceanVisuals::from_component(&view);
            self.ocean_active = has_pipeline;
            break; // one ocean per scene
        }
    }

    /// Whether any water draws this frame: the sea, or a body.
    pub fn any_active(&self) -> bool {
        self.ocean_active || self.has_bodies()
    }

    fn has_bodies(&self) -> bool {
        self.pipeline.is_some()
            && (!self.bodies.is_empty() || self.scene_bodies.values().any(|(_, b)| b.is_some()))
    }

    /// Every body to draw this frame: the scene's, then the game's.
    fn bodies_to_draw(&self) -> impl Iterator<Item = &GpuWaterBody> {
        self.scene_bodies
            .values()
            .filter_map(|(_, b)| b.as_ref())
            .chain(self.bodies.values())
    }

    fn build_body(
        &self,
        device: &wgpu::Device,
        label: &str,
        mesh: &WaterBodyMesh,
        look: WaterBodyLook,
    ) -> Result<GpuWaterBody, String> {
        let (Some(op), Some(ocean_buf)) = (&self.pipeline, &self.uniform_buffer) else {
            return Err("this device has no ocean pipeline".into());
        };
        mesh.validate()?;
        if mesh.indices.is_empty() {
            return Err("water body has no triangles".into());
        }
        Ok(GpuWaterBody::new(
            device,
            &op.ocean_bind_group_layout,
            ocean_buf,
            label,
            mesh,
            look,
        ))
    }

    /// Build the bodies `water_body` components describe. A body is rebuilt
    /// only when its component changes, and dropped with its entity.
    pub(crate) fn extract_bodies(&mut self, world: &FlintWorld, device: &wgpu::Device) {
        let mut seen = std::collections::BTreeSet::new();
        for &entity_id in world.entities_with_component(crate::components::WATER_BODY) {
            let Some(components) = world.get_components(entity_id) else {
                continue;
            };
            let Some(value) = components.get(crate::components::WATER_BODY) else {
                continue;
            };
            let name = world
                .get_name(entity_id)
                .map(str::to_string)
                .unwrap_or_else(|| format!("{entity_id:?}"));
            seen.insert(name.clone());
            if self
                .scene_bodies
                .get(&name)
                .is_some_and(|(v, _)| v == value)
            {
                continue;
            }
            let view = world.view(entity_id, crate::components::WATER_BODY);
            let look = WaterBodyLook::from_component(&view);
            let body = flint_geometry::water_body::mesh_from_component(&view)
                .and_then(|mesh| self.build_body(device, &name, &mesh, look));
            let body = match body {
                Ok(b) => Some(b),
                Err(e) => {
                    tracing::warn!("water_body `{name}`: {e}");
                    None
                }
            };
            self.scene_bodies.insert(name, (value.clone(), body));
        }
        self.scene_bodies.retain(|name, _| seen.contains(name));

        // Bodies take the sea's look and waves; a scene with bodies and no
        // ocean gets the default ocean's.
        if !self.ocean_active && self.has_bodies() && self.spectrum.is_none() {
            self.spectrum = Some(flint_geometry::ocean::WaveSpectrum::generate(
                &flint_geometry::ocean::OceanParams::default(),
            ));
        }
    }

    /// Draw water on a game's own mesh (ADR 0094): a lake at its level, a
    /// river down a valley. It shades as the sea does, with the body's own
    /// tint, wave scale and flow, and the sea's (or the default ocean's)
    /// foam, refraction and reflection. Replaces any body set with this
    /// `id`. Errs when the mesh's indices are bad or it has no triangles.
    ///
    /// A game's Rust reaches it through its renderer, which names the
    /// type: `gpu.renderer.feature_mut::<flint_ocean::render::OceanFeature>()`
    /// (it was `ExtensionGpu::set_water_body` before #1741).
    pub fn set_body(
        &mut self,
        device: &wgpu::Device,
        id: &str,
        mesh: &WaterBodyMesh,
        look: WaterBodyLook,
    ) -> Result<(), String> {
        let body = self.build_body(device, id, mesh, look)?;
        self.bodies.insert(id.to_string(), body);
        if !self.ocean_active && self.spectrum.is_none() {
            self.spectrum = Some(flint_geometry::ocean::WaveSpectrum::generate(
                &flint_geometry::ocean::OceanParams::default(),
            ));
        }
        Ok(())
    }

    /// Change a body's look and keep its mesh. Returns whether it existed.
    pub fn set_body_look(&mut self, id: &str, look: WaterBodyLook) -> bool {
        match self.bodies.get_mut(id) {
            Some(b) => {
                b.look = look;
                true
            }
            None => false,
        }
    }

    /// Remove the body set with `id`. Returns whether it existed.
    pub fn remove_body(&mut self, id: &str) -> bool {
        self.bodies.remove(id).is_some()
    }

    /// Remove every body a game set (the scene's own stay).
    pub fn clear_bodies(&mut self) {
        self.bodies.clear();
    }

    /// The hull velocities a host gave this frame ([`OceanInput::contact_velocities`]).
    pub(crate) fn set_contact_velocities(&mut self, given: &[(flint_core::EntityId, [f32; 3])]) {
        self.contact_velocities.clear();
        self.contact_velocities.extend(given.iter().copied());
    }

    /// Every `ocean_contact` entity, as drawn (#749): its world matrix gives
    /// the centre, heading and scaled extents, so a hull under a parent or
    /// posed with `rotation_quat` (as physics writes one) foams where it is.
    /// Its velocity is the host's when it gave one (physics knows it), else
    /// its drawn position differenced across frames on the waves' clock:
    /// drift and heave both count as impact against the moving water.
    pub(crate) fn extract_contact(&mut self, world: &FlintWorld, time: f64) {
        use flint_core::toml_util::toml_f32;
        let key = crate::components::OCEAN_CONTACT;
        self.contacts.clear();
        for &id in world.entities_with_component(key) {
            let Some(contact) = world.get_component(id, key) else {
                continue;
            };
            // Where the hull is drawn (#1683), so the foam rides with it
            let Some(matrix) = world.drawn_matrix(id) else {
                continue;
            };
            let half_x = contact.get("half_x").and_then(toml_f32).unwrap_or(1.0);
            let half_z = contact.get("half_z").and_then(toml_f32).unwrap_or(1.0);
            let (position, heading, half) = hull_on_water(&matrix, [half_x, half_z]);

            let motion = self.contact_motion.entry(id).or_insert(ContactMotion {
                time,
                position,
                velocity: [0.0; 3],
            });
            if let Some(given) = self.contact_velocities.get(&id) {
                motion.velocity = given.map(|v| v.clamp(-CONTACT_MAX_SPEED, CONTACT_MAX_SPEED));
            } else {
                // Clamped against teleports, lightly smoothed against
                // frame jitter.
                let dt = (time - motion.time) as f32;
                if dt > 1e-4 {
                    let k = (10.0 * dt).min(1.0);
                    for ((vel, now), was) in motion
                        .velocity
                        .iter_mut()
                        .zip(position)
                        .zip(motion.position)
                    {
                        let v = ((now - was) / dt).clamp(-CONTACT_MAX_SPEED, CONTACT_MAX_SPEED);
                        *vel += (v - *vel) * k;
                    }
                }
            }
            motion.time = time;
            motion.position = position;

            self.contacts.push(ContactHull {
                id,
                name: world.get_name(id).unwrap_or_default().to_string(),
                position,
                heading,
                half,
                velocity: motion.velocity,
            });
        }
        // Name order, so which hulls foam never rests on a HashMap's
        self.contacts.sort_by(|a, b| a.name.cmp(&b.name));
        let seen: std::collections::HashSet<_> = self.contacts.iter().map(|c| c.id).collect();
        self.contact_motion.retain(|id, _| seen.contains(id));
    }

    /// The hulls the sea foams round this frame: all of them up to
    /// `MAX_CONTACTS`, else the ones nearest `camera_pos`, warning once by
    /// name about each left out.
    pub(crate) fn contacts_to_foam(&self, camera_pos: [f32; 3]) -> Vec<&ContactHull> {
        if self.contacts.len() <= MAX_CONTACTS {
            return self.contacts.iter().collect();
        }
        let dist2 = |c: &ContactHull| {
            (0..3)
                .map(|i| (c.position[i] - camera_pos[i]).powi(2))
                .sum::<f32>()
        };
        let mut by_distance: Vec<&ContactHull> = self.contacts.iter().collect();
        by_distance.sort_by(|a, b| dist2(a).total_cmp(&dist2(b)).then(a.name.cmp(&b.name)));
        let mut warned = self.contact_warned.borrow_mut();
        for left_out in &by_distance[MAX_CONTACTS..] {
            if warned.insert(left_out.name.clone()) {
                tracing::warn!(
                    "ocean_contact on '{}': the sea foams round {} hulls at once, the nearest \
                     the camera, and this one is farther; it has no contact foam while it is",
                    left_out.name,
                    MAX_CONTACTS
                );
            }
        }
        by_distance.truncate(MAX_CONTACTS);
        by_distance
    }

    /// Write this frame's ocean uniforms (wave phases in f64, grid follows
    /// the camera), the sea's body block and every body's. Water bodies
    /// read them too (ADR 0094), sea or no sea.
    fn upload(
        &self,
        queue: &wgpu::Queue,
        view_proj: [[f32; 4]; 4],
        camera_pos: [f32; 3],
        frame: &WaterFrame,
    ) {
        if let (Some(spectrum), Some(ubuf), Some(tbuf)) =
            (&self.spectrum, &self.uniform_buffer, &self.transform_buffer)
        {
            let transform = TransformUniforms {
                view_proj,
                model: identity_matrix(),
                model_inv_transpose: identity_matrix(),
                camera_pos,
                _pad: 0.0,
            };
            queue.write_buffer_counted(tbuf, 0, bytemuck::cast_slice(&[transform]));

            let v = &self.visuals;
            let hulls = self.contacts_to_foam(camera_pos);
            // Snap the grid to inner-cell multiples so wave sampling
            // positions stay world-anchored while the mesh follows us.
            let q = v.snap_quantum();
            let grid_offset = [
                (camera_pos[0] / q).floor() * q,
                (camera_pos[2] / q).floor() * q,
            ];
            let tint = self.frame_tint.unwrap_or(v.tint).to_gpu();
            let uniforms = OceanUniformsGpu {
                waves: spectrum.to_gpu(frame.time),
                deep_color: v.deep_color,
                shallow_color: v.shallow_color,
                foam_color: v.foam_color,
                sss_color: v.sss_color,
                grid_offset,
                num_waves: spectrum.waves.len() as u32,
                enable_tonemapping: frame.tonemapping,
                grid_scale: v.grid_scale,
                fade_start: v.fade_start,
                fade_end: v.fade_end,
                foam_threshold: v.foam_threshold,
                foam_noise_scale: v.foam_noise_scale,
                ramp_steps: v.ramp_steps,
                specular_strength: v.specular_strength,
                time: (frame.time % 100_000.0) as f32,
                absorption_color: v.absorption_color,
                turbidity: v.turbidity,
                refraction_strength: v.refraction_strength,
                camera_near: self.camera_near_far.0,
                camera_far: self.camera_near_far.1,
                grab_enabled: u32::from(self.grab_this_frame),
                sky_zenith: frame.sky.zenith,
                sky_horizon: frame.sky.horizon,
                sky_haze: frame.sky.haze,
                // Reflections need a procedural sky to reflect; scenes
                // with a texture skybox (or none) keep the old look.
                sky_reflection_strength: if frame.sky_active {
                    v.sky_reflection_strength
                } else {
                    0.0
                },
                // Contact foam is off (strength 0) without a hull.
                splash_strength: if hulls.is_empty() {
                    0.0
                } else {
                    v.splash_strength
                },
                splash_width: v.splash_width,
                splash_flicker_speed: v.splash_flicker_speed,
                splash_baseline: v.splash_baseline,
                splash_noise_scale: v.splash_noise_scale,
                splash_response: v.splash_response,
                contact_count: hulls.len() as u32,
                hulls: {
                    let mut gpu = [ContactHullGpu::default(); MAX_CONTACTS];
                    for (slot, hull) in gpu.iter_mut().zip(&hulls) {
                        *slot = hull.to_gpu();
                    }
                    gpu
                },
                band_wobble: v.band_wobble,
                band_dither: v.band_dither,
                band_dither_scale: v.band_dither_scale,
                rain_ripple: v.rain_ripple,
                foam_glow: [
                    v.foam_glow_color[0],
                    v.foam_glow_color[1],
                    v.foam_glow_color[2],
                    v.foam_glow,
                ],
                // The tint (#746): the remap happens in-shader AFTER a
                // script's palette lands in these uniforms, so it can never
                // race it
                tint: tint.0,
                tint_flags: tint.1,
                // Shoreline foam reads the grab pass's depth: off
                // without it, whatever the component says.
                shore_foam_width: if self.grab_this_frame {
                    v.shore_foam_width
                } else {
                    0.0
                },
                shore_foam_strength: v.shore_foam_strength,
                shore_foam_color: v.shore_foam_color,
                shore_foam_speed: v.shore_foam_speed,
                shore_foam_reach: v.shore_foam_reach,
                _pad_shore: [0.0; 2],
                tint_deep: tint.2[0],
                tint_shallow: tint.2[1],
                tint_sss: tint.2[2],
                tint_foam: tint.2[3],
                tint_sky: tint.2[4],
            };
            queue.write_buffer_counted(ubuf, 0, bytemuck::cast_slice(&[uniforms]));

            // Each body's look, its missing colours the sea's as they
            // stand this frame (so a time-of-day palette tints them too).
            if let Some(sea_buf) = &self.sea_body_buffer {
                let sea = WaterBodyUniformsGpu::sea(v);
                queue.write_buffer_counted(sea_buf, 0, bytemuck::cast_slice(&[sea]));
            }
            for b in self.bodies_to_draw() {
                let u = WaterBodyUniformsGpu::of(&b.look, v, b.flowing);
                queue.write_buffer_counted(&b.uniform_buffer, 0, bytemuck::cast_slice(&[u]));
            }
        }
    }

    /// Draw the sea and then the bodies (after all opaque: writes depth so
    /// fog applies; group 3 holds the grab-pass snapshots, or dummies when
    /// the grab didn't run).
    fn draw_water(
        &self,
        render_pass: &mut wgpu::RenderPass<'_>,
        light_bind_group: &wgpu::BindGroup,
        pick: PipelinePick<'_>,
    ) {
        let grab_bg = if self.grab_this_frame {
            self.grab.bind_group.as_ref()
        } else {
            self.grab_dummy_bind_group.as_ref()
        };
        if let (Some(op), Some(ocean_bg), Some(transform_bg), Some(grab_bg)) = (
            &self.pipeline,
            &self.uniform_bind_group,
            &self.transform_bind_group,
            grab_bg,
        ) {
            render_pass.set_bind_group(0, transform_bg, &[]);
            render_pass.set_bind_group(2, light_bind_group, &[]);
            render_pass.set_bind_group(3, grab_bg, &[]);
            // Each pipeline's twin in a replay's overdraw view (#1817)
            if self.ocean_active && pick.set(render_pass, &op.pipeline) {
                render_pass.set_bind_group(1, ocean_bg, &[]);
                render_pass.set_vertex_buffer(0, op.grid_vertex_buffer.slice(..));
                render_pass
                    .set_index_buffer(op.grid_index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                render_pass.draw_indexed(0..op.grid_index_count, 0, 0..1);
            }
            // Lakes and rivers (ADR 0094): after the sea, depth-tested,
            // so one above sea level hides the sea beneath it.
            let mut bodies = self.bodies_to_draw().peekable();
            if bodies.peek().is_some() && pick.set(render_pass, &op.body_pipeline) {
                for b in bodies {
                    render_pass.set_bind_group(1, &b.bind_group, &[]);
                    render_pass.set_vertex_buffer(0, b.vertex_buffer.slice(..));
                    render_pass
                        .set_index_buffer(b.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    render_pass.draw_indexed(0..b.index_count, 0, 0..1);
                }
            }
        }
    }

    /// The tint this frame draws over the component's, as a capture keeps it.
    fn tint_state(t: &OceanTint) -> OceanTintState {
        OceanTintState {
            amount: t.amount,
            deep: t.deep,
            shallow: t.shallow,
            sss: t.sss,
            foam: t.foam,
            sky: t.sky,
            ramp_steps: t.ramp_steps,
            band_wobble: t.band_wobble,
            pools: t.pools,
            keep_light: t.keep_light,
            below: t.below,
        }
    }

    fn tint_of(t: &OceanTintState) -> OceanTint {
        OceanTint {
            amount: t.amount,
            deep: t.deep,
            shallow: t.shallow,
            sss: t.sss,
            foam: t.foam,
            sky: t.sky,
            ramp_steps: t.ramp_steps,
            band_wobble: t.band_wobble,
            pools: t.pools,
            keep_light: t.keep_light,
            below: t.below,
        }
    }

    /// The tint a frame's inputs draw over the component's: the host's
    /// [`OceanInput::tint`] (a replay's), else the render mode it drew.
    fn tint_from(inputs: &FeatureInputs<'_>) -> Option<OceanTint> {
        inputs.get::<OceanInput>().and_then(|i| i.tint).or_else(|| {
            inputs
                .get::<RenderMode>()
                .and_then(|m| OceanTint::of_render_mode(m.mode, m.mix))
        })
    }
}

impl RenderFeature for OceanFeature {
    fn name(&self) -> &'static str {
        crate::PACKAGE_NAME
    }

    fn kinds(&self) -> &'static [KindAnswers] {
        &[]
    }

    /// It reads its components in `prepare`, not in the core's walk
    fn entity_components(&self) -> &'static [&'static str] {
        &[]
    }

    fn entity(
        &mut self,
        _: &mut EntityCx<'_>,
        _: &FlintWorld,
        _: flint_core::EntityId,
        _: [[f32; 4]; 4],
    ) -> bool {
        false
    }

    fn places(&self) -> &'static [PlaceAt] {
        &PLACES
    }

    fn build_pipelines(&mut self, cx: &PipelineCx<'_>) {
        let (device, format, samples) = (cx.device, cx.format, cx.samples);
        let layouts = cx.layouts;
        // The underside is built at its first frame, at this target
        self.scene_target = Some((format, samples));
        self.underside = None;
        // Kept across renderers on the device by the set's key (#911); left
        // out when its shader fails on this GPU, as the core's was
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            flint_render::pipeline_cache::shared(device, "scene: ocean", cx.cache_key(), || {
                OceanPipeline::new(device, format, layouts.transform, layouts.lights, samples)
            })
        }))
        .map_err(|_| tracing::warn!("Ocean pipeline creation failed — ocean disabled"))
        .ok();
        match built {
            Some(pipeline) => {
                if self.uniform_buffer.is_none() {
                    self.make_buffers(device, &pipeline, layouts.transform);
                }
                self.pipeline = Some(pipeline);
            }
            None => self.pipeline = None,
        }
    }

    fn new_view(&self) -> Option<Box<dyn std::any::Any + Send>> {
        Some(Box::new(OceanGrab::default()))
    }

    fn swap_view(&mut self, view: &mut Box<dyn std::any::Any + Send>) {
        if let Some(grab) = view.downcast_mut::<OceanGrab>() {
            std::mem::swap(&mut self.grab, grab);
        }
    }

    fn bind_scene(&mut self, _: &mut BindCx<'_>, _: &FlintWorld) {
        // The scene's water is read each frame (`prepare`), and a game's
        // bodies outlive a scene, as they did in the core. A new scene may
        // hear about its underside again
        self.underside_warned = false;
    }

    fn prepare(&mut self, cx: &mut PrepareCx<'_>, world: &FlintWorld, inputs: &FeatureInputs<'_>) {
        // The host's share first, as the core took it before reading the world
        let given = inputs
            .get::<OceanInput>()
            .map_or(&[][..], |i| i.contact_velocities.as_slice());
        self.set_contact_velocities(given);
        self.frame_tint = Self::tint_from(inputs);
        // The scene's sea (the spectrum regenerated only on change), hulls
        // and bodies
        let has_pipeline = self.pipeline.is_some();
        self.extract_ocean(world, has_pipeline);
        self.extract_contact(world, cx.time);
        self.extract_bodies(world, cx.device);
        // The scene's surface, seen from below where it asks and has no sea
        self.water_surface = cx.water().surface;
        self.extract_underside(world);
        if self.underside_look.is_some() && self.water_surface.is_some() && !self.ocean_active {
            self.ensure_underside(cx);
        }
        if self.any_active() {
            // The water always binds group 3; make sure the placeholder
            // exists even on paths where the grab never runs
            self.ensure_grab_dummy(cx.device);
            // and the refraction reads the opaque scene's copy
            cx.ask_grab();
        }
    }

    fn camera(&mut self, cx: &CameraCx<'_>) {
        self.grab_this_frame = cx.grab && self.pipeline.is_some();
        self.camera_near_far = (cx.near, cx.far);
        if self.grab_this_frame {
            self.ensure_grab(cx.device, cx.size.0, cx.size.1);
            if self.grab.bind_group.is_none() {
                self.grab_this_frame = false;
            }
        }
        // The uniforms (wave phases in f64, the grid following the camera);
        // water bodies read them too (ADR 0094), sea or no sea
        if self.any_active() {
            self.upload(
                cx.queue,
                cx.view_proj,
                cx.camera_pos,
                &WaterFrame {
                    time: cx.time,
                    tonemapping: cx.tonemapping,
                    sky: cx.sky,
                    sky_active: cx.sky_active,
                },
            );
        }
        self.underside_this_frame = self.underside.is_some()
            && underside::draws(
                self.underside_look.is_some(),
                self.water_surface,
                cx.camera_pos[1],
                self.ocean_active,
            );
        if self.underside_this_frame {
            self.upload_underside(cx);
        }
    }

    fn encode(&mut self, _: Place, _: &mut EncodeCx<'_>) {}

    /// The blit: the opaque scene's colour and depth into the copies the
    /// water samples for its refraction and shoreline.
    fn grab(&self, cx: &mut EncodeCx<'_>) {
        let (Some(op), Some(scene), Some(depth), Some(color_copy), Some(depth_copy)) = (
            &self.pipeline,
            cx.target,
            cx.depth,
            self.grab.color.as_ref(),
            self.grab.depth.as_ref(),
        ) else {
            return;
        };
        let device = cx.device;
        let mut blit = self.grab.blit.lock().unwrap_or_else(|e| e.into_inner());
        if !blit
            .as_ref()
            .is_some_and(|(s, d, _)| s == scene && d == depth)
        {
            let group = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                layout: &op.blit_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(scene),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(depth),
                    },
                ],
                label: Some("Grab Blit Bind Group"),
            });
            *blit = Some((scene.clone(), depth.clone(), group));
        }
        let Some((_, _, blit_bind_group)) = blit.as_ref() else {
            return;
        };
        let mut blit_pass = cx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Ocean Grab Blit"),
            color_attachments: &[
                Some(wgpu::RenderPassColorAttachment {
                    view: &color_copy.1,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                }),
                Some(wgpu::RenderPassColorAttachment {
                    view: &depth_copy.1,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                        store: wgpu::StoreOp::Store,
                    },
                }),
            ],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        blit_pass.set_pipeline(&op.blit_pipeline);
        blit_pass.set_bind_group(0, blit_bind_group, &[]);
        blit_pass.draw(0..3, 0..1);
    }

    fn draw(&self, place: Place, cx: &mut PassCx<'_, '_>) {
        if place == PLACES[0].place {
            let pick = cx.pick();
            self.draw_water(cx.pass, cx.lights, pick);
            if self.underside_this_frame {
                let pick = cx.pick();
                self.draw_underside(cx.pass, cx.lights, pick);
            }
        }
    }

    fn records(&self, _: Place) -> Records {
        Records::Yes
    }

    fn casts_into(&self, _: usize, _: Option<f32>) -> bool {
        false
    }

    fn draws_at(&self, place: Place) -> bool {
        place == PLACES[0].place && (self.any_active() || self.underside_this_frame)
    }

    /// The water is no list of draws: its place is named in the pass's `also`
    fn listed(&self, _: Place, _: &mut dyn FnMut(Listed)) -> bool {
        false
    }

    fn targets(&self) -> Vec<(&'static str, wgpu::Texture)> {
        let mut out = Vec::new();
        if let Some((t, _)) = &self.grab.color {
            out.push((GRAB_COLOR, t.clone()));
        }
        if let Some((t, _)) = &self.grab.depth {
            out.push((GRAB_DEPTH, t.clone()));
        }
        out
    }

    fn texture_bytes(&self) -> u64 {
        0
    }

    fn draw_items(&self, _: PassKind, _: &mut PassCx<'_, '_>, _: &[&FeatureDraw]) {}

    fn submitted(&mut self) {}

    fn capture(&self, _: &mut CaptureCx<'_>) -> Option<serde_json::Value> {
        None
    }

    fn restore(
        &mut self,
        _: &mut RestoreCx<'_>,
        _: RestoreSection<'_>,
        _: &InputFiles,
    ) -> Vec<String> {
        Vec::new()
    }

    /// The tint the frame drew over the component's and the hulls' given
    /// velocities, by name; `None` when it had neither.
    fn fresh_only(&self, _: &FlintWorld) -> Vec<String> {
        Vec::new()
    }

    fn capture_input(
        &self,
        inputs: &FeatureInputs<'_>,
        world: &FlintWorld,
        _: &mut InputFiles,
    ) -> Option<serde_json::Value> {
        let tint = Self::tint_from(inputs);
        let velocities: std::collections::BTreeMap<String, [f32; 3]> = inputs
            .get::<OceanInput>()
            .map(|i| {
                i.contact_velocities
                    .iter()
                    .map(|(id, v)| (flint_render::frame_replay::entity_name(world, *id), *v))
                    .collect()
            })
            .unwrap_or_default();
        if tint.is_none() && velocities.is_empty() {
            return None;
        }
        let mut section = serde_json::Map::new();
        if let Some(t) = &tint {
            section.insert(
                "tint".into(),
                serde_json::to_value(Self::tint_state(t)).ok()?,
            );
        }
        if !velocities.is_empty() {
            section.insert(
                "contact_velocities".into(),
                serde_json::to_value(velocities).ok()?,
            );
        }
        Some(serde_json::Value::Object(section))
    }

    fn restore_input(
        &self,
        section: InputSection<'_>,
        world: &FlintWorld,
        _: &InputFiles,
    ) -> Option<OwnedInput> {
        let (tint, velocities): (
            Option<OceanTintState>,
            std::collections::BTreeMap<String, [f32; 3]>,
        ) = match section {
            InputSection::Written(v) => (
                v.get("tint")
                    .and_then(|t| serde_json::from_value(t.clone()).ok()),
                v.get("contact_velocities")
                    .and_then(|c| serde_json::from_value(c.clone()).ok())
                    .unwrap_or_default(),
            ),
            // A capture from before #1741: the core's own two fields
            InputSection::Legacy(inputs) => (
                inputs.frame.ocean_tint.clone(),
                inputs.frame.contact_velocities.clone(),
            ),
        };
        let contact_velocities: Vec<_> = velocities
            .iter()
            .filter_map(|(name, v)| Some((world.get_id(name)?, *v)))
            .collect();
        if tint.is_none() && contact_velocities.is_empty() {
            return None;
        }
        Some(Box::new(OceanInput {
            tint: tint.as_ref().map(Self::tint_of),
            contact_velocities,
        }))
    }

    fn knobs(&self) -> &'static [Knob] {
        &[]
    }

    fn knob_mut(&mut self, _: &str) -> Option<KnobMut<'_>> {
        None
    }

    fn models(&self) -> Option<&dyn flint_render::feature::FeatureModels> {
        None
    }

    fn models_mut(&mut self) -> Option<&mut dyn flint_render::feature::FeatureModels> {
        None
    }
}

#[cfg(test)]
mod contact_tests;
