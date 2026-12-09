//! Auto exposure (#1891): the light adapts from sunlit snow to a tree well,
//! as eyes do.
//!
//! With `[post_process] auto_exposure = true` the frame meters its own HDR
//! picture and the composite multiplies by the adapted exposure instead of
//! `exposure`, which becomes the compensation on the meter's key (as a
//! camera's exposure compensation is). The measure and the adaptation are
//! two compute dispatches in the frame's one encoder, between the HDR
//! stage and the composite (`auto_exposure.wgsl`): the composite reads the
//! result from a storage buffer the same frame, so nothing waits on a
//! read-back and nothing lags a frame.
//!
//! What it meters (the WGSL's constants; [`metered`] is their CPU mirror):
//! a histogram of log2 luminance, each texel weighted toward the centre by
//! `exposure_center_weight`. The mean of its middle 80% is put at middle
//! grey times the compensation; the texel at 98% is held under
//! [`CEILING`], so the brightest of the picture never clips whatever the
//! mean asks; then `exposure_min..exposure_max` (stops: 0 is x1).
//!
//! It adapts in stops, exponentially, at `exposure_speed_brighten` when the
//! picture must come up and `exposure_speed_darken` when it must go down.
//! The first frame a view draws with it, the first after a scene binds and
//! the first after it is switched on settle at once, so `flint render` (a
//! still is one frame) draws the adapted picture, and `flint capture` /
//! `--frame-step` adapt on their fixed clocks, the same every run.
//!
//! Nothing of it exists until a frame asks: a scene without `auto_exposure`
//! builds no pipeline and makes no buffer, and its composite takes the
//! branch it always did (`params.exposure`), so it draws byte-identical.

use crate::gpu_counts::{CountedBuffer, CountedDevice, CountedQueue};
use crate::TrustedShader;
use bytemuck::{Pod, Zeroable};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The meter's shader.
pub const AUTO_EXPOSURE_WGSL: &str = include_str!("auto_exposure.wgsl");

/// The frame part's label: its timer scope, debug group and pass.
pub const LABEL: &str = "Auto exposure";

/// Histogram bins (the WGSL's `BINS`).
pub const BINS: usize = 128;
/// The log2 luminance bin 0 holds everything under, and the top bin's end.
pub const LOG_MIN: f32 = -12.0;
pub const LOG_MAX: f32 = 8.0;
/// The shares the mean is taken between.
pub const LOW_SHARE: f32 = 0.10;
pub const HIGH_SHARE: f32 = 0.90;
/// The highlight guard: the texel at this share is held under [`CEILING`].
pub const GUARD_SHARE: f32 = 0.98;
/// Where the guard holds the bright end, after exposure: ACES puts it at
/// 95% of white, so it still shades.
pub const CEILING: f32 = 3.0;
/// Middle grey, the key the mean is put at.
pub const KEY: f32 = 0.18;

const BIN_WIDTH: f32 = (LOG_MAX - LOG_MIN) / (BINS as f32 - 1.0);

/// The meter's uniforms (the WGSL's `ExposureParams`).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct ExposureParams {
    pub ev_min: f32,
    pub ev_max: f32,
    pub speed_brighten: f32,
    pub speed_darken: f32,
    pub center_weight: f32,
    pub dt: f32,
    pub snap: f32,
    pub compensation_ev: f32,
    pub size: [u32; 2],
    pub _pad: [u32; 2],
}

/// What the meter keeps between frames and the composite reads (the
/// WGSL's `ExposureState`): the adapted EV, `2^ev`, whether it has
/// metered, and the EV it was heading for.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, Pod, Zeroable, PartialEq)]
pub struct ExposureState {
    pub ev: f32,
    pub scale: f32,
    pub primed: f32,
    pub target_ev: f32,
}

/// The settings a frame meters with, from the drawn config.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metering {
    pub ev_min: f32,
    pub ev_max: f32,
    pub speed_brighten: f32,
    pub speed_darken: f32,
    pub center_weight: f32,
    /// log2 of `exposure`, the compensation.
    pub compensation_ev: f32,
}

impl Metering {
    pub fn of(config: &crate::postprocess::PostProcessConfig) -> Self {
        Self {
            ev_min: config.exposure_min,
            ev_max: config.exposure_max,
            speed_brighten: config.exposure_speed_brighten,
            speed_darken: config.exposure_speed_darken,
            center_weight: config.exposure_center_weight,
            compensation_ev: config.exposure.max(1e-6).log2(),
        }
    }
}

/// The bin a luminance lands in, or `None` for a texel left out (NaN,
/// infinity): the WGSL's `bin_of`.
pub fn bin_of(lum: f32) -> Option<usize> {
    if lum.is_nan() || lum >= 3.0e38 {
        return None;
    }
    if lum <= LOG_MIN.exp2() {
        return Some(0);
    }
    let t = (lum.log2() - LOG_MIN) / (LOG_MAX - LOG_MIN);
    Some(1 + ((t.max(0.0) * (BINS as f32 - 1.0)) as usize).min(BINS - 2))
}

fn bin_floor(b: usize) -> f32 {
    if b == 0 {
        LOG_MIN
    } else {
        LOG_MIN + (b - 1) as f32 * BIN_WIDTH
    }
}

fn bin_centre(b: usize) -> f32 {
    if b == 0 {
        LOG_MIN
    } else {
        bin_floor(b) + 0.5 * BIN_WIDTH
    }
}

/// The EV a histogram meters at: the WGSL's `cs_adapt` before it steps.
/// An empty histogram meters at the compensation alone.
pub fn metered(histogram: &[u32; BINS], m: &Metering) -> f32 {
    let (lo_ev, hi_ev) = (m.ev_min.min(m.ev_max), m.ev_min.max(m.ev_max));
    let total: u32 = histogram.iter().sum();
    if total == 0 {
        return m.compensation_ev.clamp(lo_ev, hi_ev);
    }
    let all = total as f32;
    let (low, high, guard) = (all * LOW_SHARE, all * HIGH_SHARE, all * GUARD_SHARE);
    let (mut below, mut sum_w, mut sum_log) = (0.0f32, 0.0f32, 0.0f32);
    let mut guard_log = LOG_MAX;
    let mut guarded = false;
    for (b, &count) in histogram.iter().enumerate() {
        let n = count as f32;
        let (a, z) = (below.max(low), (below + n).min(high));
        if z > a {
            sum_w += z - a;
            sum_log += (z - a) * bin_centre(b);
        }
        if !guarded && n > 0.0 && below + n >= guard {
            let into = if b > 0 {
                ((guard - below) / n).clamp(0.0, 1.0) * BIN_WIDTH
            } else {
                0.0
            };
            guard_log = bin_floor(b) + into;
            guarded = true;
        }
        below += n;
    }
    let mean_log = sum_log / sum_w.max(1e-6);
    let key_ev = KEY.log2() - mean_log + m.compensation_ev;
    let guard_ev = CEILING.log2() - guard_log;
    key_ev.min(guard_ev).clamp(lo_ev, hi_ev)
}

/// One frame's step from `ev` toward `target` over `dt` seconds: the
/// WGSL's adaptation.
pub fn adapt(ev: f32, target: f32, dt: f32, m: &Metering) -> f32 {
    let speed = if target > ev {
        m.speed_brighten
    } else {
        m.speed_darken
    };
    let k = 1.0 - (-dt.max(0.0) * speed.max(0.0)).exp();
    ev + (target - ev) * k
}

/// The meter's pipelines and their layout: immutable, kept across
/// renderers by the pipeline cache (#911).
pub(crate) struct ExposurePipelines {
    histogram: wgpu::ComputePipeline,
    adapt: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
}

impl ExposurePipelines {
    pub(crate) fn new(device: &wgpu::Device) -> Arc<Self> {
        crate::pipeline_cache::shared(device, "post: auto_exposure", (), || {
            let module = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Auto Exposure Shader"),
                source: wgpu::ShaderSource::Wgsl(AUTO_EXPOSURE_WGSL.into()),
            });
            let storage = |binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            };
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Auto Exposure BGL"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    storage(1),
                    storage(2),
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                ],
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Auto Exposure Pipeline Layout"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            let pipeline = |label, entry| {
                device.create_compute_pipeline_counted(&wgpu::ComputePipelineDescriptor {
                    label: Some(label),
                    layout: Some(&pipeline_layout),
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                })
            };
            Self {
                histogram: pipeline("Auto Exposure Histogram", "cs_histogram"),
                adapt: pipeline("Auto Exposure Adapt", "cs_adapt"),
                layout,
            }
        })
    }
}

/// A view's meter: its buffers, made the first frame it meters, and when
/// it next settles at once. Held by the view's `PostProcessResources`, so a
/// resize (which makes them anew) settles too.
pub(crate) struct ExposureTargets {
    params: CountedBuffer,
    histogram: CountedBuffer,
    pub(crate) state: CountedBuffer,
}

impl ExposureTargets {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let buffer = |label, size, usage| {
            device.create_buffer_counted(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            params: buffer(
                "Auto Exposure Params",
                std::mem::size_of::<ExposureParams>() as u64,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            histogram: buffer(
                "Auto Exposure Histogram",
                (BINS * 4) as u64,
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            ),
            // Zeroed at creation (wgpu clears new buffers): not primed, so
            // the first frame settles whatever the CPU asks
            state: buffer(
                "Auto Exposure State",
                std::mem::size_of::<ExposureState>() as u64,
                wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            ),
        }
    }
}

/// When a view's meter settles at once instead of adapting: asked by a
/// new scene, and by a frame that meters after one that didn't.
#[derive(Debug, Default)]
pub(crate) struct Settle {
    asked: AtomicBool,
    metered_last: AtomicBool,
}

impl Settle {
    /// The next frame that meters settles at once (a scene bound).
    pub(crate) fn ask(&self) {
        self.asked.store(true, Ordering::Relaxed);
    }

    /// This frame meters (`on`) or doesn't; true when it should settle.
    pub(crate) fn frame(&self, on: bool) -> bool {
        let was = self.metered_last.swap(on, Ordering::Relaxed);
        on && (self.asked.swap(false, Ordering::Relaxed) || !was)
    }
}

/// Record the meter for one frame: clear the histogram, fill it from
/// `scene` (`size` texels), and step the state.
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    pipelines: &ExposurePipelines,
    targets: &ExposureTargets,
    binds: &crate::bind_cache::BindCache,
    scene: &wgpu::TextureView,
    size: (u32, u32),
    metering: &Metering,
    dt: f32,
    snap: bool,
) {
    let params = ExposureParams {
        ev_min: metering.ev_min,
        ev_max: metering.ev_max,
        speed_brighten: metering.speed_brighten,
        speed_darken: metering.speed_darken,
        center_weight: metering.center_weight,
        dt,
        snap: if snap { 1.0 } else { 0.0 },
        compensation_ev: metering.compensation_ev,
        size: [size.0.max(1), size.1.max(1)],
        _pad: [0; 2],
    };
    queue.write_buffer_counted(&targets.params, 0, bytemuck::bytes_of(&params));
    let group = binds.get_bound(
        "auto exposure",
        0,
        &[crate::bind_cache::Bound::View(scene)],
        || {
            device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                label: Some("Auto Exposure BG"),
                layout: &pipelines.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: targets.params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: targets.histogram.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: targets.state.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(scene),
                    },
                ],
            })
        },
    );
    encoder.clear_buffer(&targets.histogram, 0, None);
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some("Auto Exposure Pass"),
        timestamp_writes: None,
    });
    pass.set_bind_group(0, &*group, &[]);
    pass.set_pipeline(&pipelines.histogram);
    pass.dispatch_workgroups(params.size[0].div_ceil(16), params.size[1].div_ceil(16), 1);
    pass.set_pipeline(&pipelines.adapt);
    pass.dispatch_workgroups(1, 1, 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metering() -> Metering {
        Metering {
            ev_min: -10.0,
            ev_max: 10.0,
            speed_brighten: 3.0,
            speed_darken: 5.0,
            center_weight: 0.0,
            compensation_ev: 0.0,
        }
    }

    /// A histogram of `parts`: (luminance, texels)
    fn histogram(parts: &[(f32, u32)]) -> [u32; BINS] {
        let mut h = [0u32; BINS];
        for &(lum, n) in parts {
            h[bin_of(lum).unwrap()] += n;
        }
        h
    }

    #[test]
    fn the_shader_parses_and_validates_and_mirrors_the_constants() {
        let module = naga::front::wgsl::parse_str(AUTO_EXPOSURE_WGSL).expect("parses");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("validates");
        let constant = |name: &str| {
            let line = AUTO_EXPOSURE_WGSL
                .lines()
                .find(|l| l.starts_with(&format!("const {name}:")))
                .unwrap_or_else(|| panic!("const {name} in the WGSL"));
            let value = line.split('=').nth(1).unwrap().trim().trim_end_matches(';');
            value.trim_end_matches('u').parse::<f32>().unwrap()
        };
        assert_eq!(constant("BINS"), BINS as f32);
        for (name, value) in [
            ("LOG_MIN", LOG_MIN),
            ("LOG_MAX", LOG_MAX),
            ("LOW_SHARE", LOW_SHARE),
            ("HIGH_SHARE", HIGH_SHARE),
            ("GUARD_SHARE", GUARD_SHARE),
            ("CEILING", CEILING),
            ("KEY", KEY),
        ] {
            assert_eq!(constant(name), value, "{name}");
        }
    }

    #[test]
    fn the_uniforms_are_the_wgsl_size() {
        assert_eq!(std::mem::size_of::<ExposureParams>(), 48);
        assert_eq!(std::mem::size_of::<ExposureState>(), 16);
    }

    #[test]
    fn a_grey_world_meters_to_middle_grey() {
        // Everything at 0.72 (two stops over middle grey): two stops down
        let ev = metered(&histogram(&[(0.72, 10_000)]), &metering());
        assert!((ev - -2.0).abs() < 0.1, "{ev}");
    }

    #[test]
    fn a_dark_scene_brightens_until_its_highlights_reach_the_ceiling() {
        // A tree well: mostly 0.02, with 5% of snow in shade at 0.15. The
        // key alone asks +3.2 EV; the guard stops where 0.15 meets the
        // ceiling, log2(3 / 0.15) = 4.3, so the key wins
        let well = histogram(&[(0.02, 9_500), (0.15, 500)]);
        let ev = metered(&well, &metering());
        assert!((ev - (KEY / 0.02).log2()).abs() < 0.15, "{ev}");
        // ...and with +2 EV of compensation the guard holds it
        let ev = metered(
            &well,
            &Metering {
                compensation_ev: 2.0,
                ..metering()
            },
        );
        assert!((ev - (CEILING / 0.15).log2()).abs() < 0.2, "{ev}");
    }

    #[test]
    fn sunlit_snow_never_clips_however_much_compensation_is_asked() {
        // The apron in the sun: snow at 2.4 to 3.2, a sliver of sky
        let apron = histogram(&[(2.4, 6_000), (3.2, 3_000), (1.0, 1_000)]);
        for comp in [0.0, 2.0, 4.0, 8.0] {
            let ev = metered(
                &apron,
                &Metering {
                    compensation_ev: comp,
                    ..metering()
                },
            );
            // The brightest snow after exposure stays at or under the
            // ceiling, a bin's width of slack
            assert!(
                3.2 * ev.exp2() <= CEILING * BIN_WIDTH.exp2(),
                "{comp}: {ev}"
            );
        }
    }

    #[test]
    fn the_limits_hold_and_may_be_written_either_way_round() {
        let black = histogram(&[(1e-5, 1_000)]);
        let lim = Metering {
            ev_min: 2.0,
            ev_max: -1.0,
            ..metering()
        };
        assert_eq!(metered(&black, &lim), 2.0);
        let sun = histogram(&[(5000.0, 1_000)]);
        assert_eq!(metered(&sun, &lim), -1.0);
        assert_eq!(metered(&[0; BINS], &lim), 0.0);
    }

    #[test]
    fn nan_and_infinity_are_left_out() {
        assert_eq!(bin_of(f32::NAN), None);
        assert_eq!(bin_of(f32::INFINITY), None);
        assert_eq!(bin_of(0.0), Some(0));
        assert_eq!(bin_of(1e9), Some(BINS - 1));
    }

    #[test]
    fn brightening_is_within_a_second_and_each_speed_is_its_own() {
        let m = metering();
        // From the apron (-1 EV) into the trees (+3 EV), 60 steps a second
        let mut ev = -1.0;
        for _ in 0..60 {
            ev = adapt(ev, 3.0, 1.0 / 60.0, &m);
        }
        assert!(3.0 - ev < 0.25, "{ev}: 95% of the way after a second");
        // Each step is short of the target: no overshoot, so no flicker
        let mut ev = -1.0;
        for _ in 0..600 {
            let next = adapt(ev, 3.0, 1.0 / 60.0, &m);
            // (equal once it has arrived, in f32)
            assert!(next >= ev && next <= 3.0);
            ev = next;
        }
        // Darkening runs at its own speed, faster here
        let up = adapt(0.0, 1.0, 0.1, &m) - 0.0;
        let down = 1.0 - adapt(1.0, 0.0, 0.1, &m);
        assert!(down > up, "{down} {up}");
        // dt 0 holds still
        assert_eq!(adapt(0.5, 3.0, 0.0, &m), 0.5);
    }

    #[test]
    fn a_frame_settles_when_asked_and_after_a_frame_without_it() {
        let settle = Settle::default();
        assert!(settle.frame(true), "the first frame settles");
        assert!(!settle.frame(true));
        settle.ask();
        assert!(settle.frame(true), "a new scene settles");
        assert!(!settle.frame(true));
        assert!(!settle.frame(false));
        assert!(settle.frame(true), "switched back on settles");
        settle.ask();
        assert!(!settle.frame(false), "a frame that doesn't meter doesn't");
        assert!(settle.frame(true), "the ask waits for one that does");
    }
}
