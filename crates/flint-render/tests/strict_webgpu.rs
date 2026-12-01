//! Strict WebGPU mode, the web player's check on a native run (#1357).
//!
//! The web player gets only WebGPU's features. Under
//! `InstanceFlags::STRICT_WEBGPU_COMPLIANCE` (`WGPU_STRICT_WEBGPU_COMPLIANCE`,
//! which `gpu_select::instance` now reads) a native device is held to the
//! same set, so a native-only feature fails on a PR, not in a browser.
//! These tests show the guard works: the variable reaches Flint's
//! instance; under it the adapter offers nothing past the web's features,
//! a device asked for every native-only feature the GPU has gets none of
//! them (wgpu-core takes them out of the request rather than failing it),
//! so Flint's own path that wants one (the draw times) is gated off;
//! `LoadOp::DontCare` is refused; and the renderer draws a frame on the
//! strict device with no validation error.
//!
//! The GPU test makes its own instance with the flag set rather than
//! through the variable (the other test here writes the variable), and
//! makes one device, so it doesn't need `tests/shared_gpu`.

#![allow(clippy::disallowed_methods)] // the test's own instance, targets and waits, uncounted (#1091)

use flint_ecs::FlintWorld;
use flint_render::{gpu_select, Camera, RendererConfig, SceneRenderer};

const SIZE: u32 = 64;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// What wgpu-core leaves on a strict device beyond WebGPU's own features
/// (`limits::EXEMPT_FEATURES`, wgpu-core 30: video and 16-bit-norm
/// formats, which it never buckets).
const EXEMPT: wgpu::Features = wgpu::Features::EXTERNAL_TEXTURE
    .union(wgpu::Features::TEXTURE_FORMAT_NV12)
    .union(wgpu::Features::TEXTURE_FORMAT_P010)
    .union(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM);

const STRICT_VAR: &str = "WGPU_STRICT_WEBGPU_COMPLIANCE";

/// The issue's first box, from the code's side: wgpu's variables reach
/// the flags every Flint instance is made with (before #1357 none did).
#[test]
fn wgpus_variables_reach_flints_instance() {
    let strict = wgpu::InstanceFlags::STRICT_WEBGPU_COMPLIANCE;
    std::env::remove_var(STRICT_VAR);
    assert!(!gpu_select::instance_flags().contains(strict));
    assert!(!gpu_select::strict_webgpu());

    std::env::set_var(STRICT_VAR, "1");
    assert!(gpu_select::instance_flags().contains(strict));
    assert!(gpu_select::strict_webgpu());
    // wgpu's rule: 0 is off, anything else on
    std::env::set_var(STRICT_VAR, "0");
    assert!(!gpu_select::strict_webgpu());
    std::env::remove_var(STRICT_VAR);

    // The others come through the same call
    std::env::set_var("WGPU_GPU_BASED_VALIDATION", "1");
    assert!(gpu_select::instance_flags().contains(wgpu::InstanceFlags::GPU_BASED_VALIDATION));
    std::env::remove_var("WGPU_GPU_BASED_VALIDATION");
    assert!(!gpu_select::instance_flags().contains(wgpu::InstanceFlags::GPU_BASED_VALIDATION));
}

fn instance(flags: wgpu::InstanceFlags) -> wgpu::Instance {
    wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: gpu_select::backends(),
        flags,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    })
}

fn target(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::Texture {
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
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

/// The issue's third box: under strict mode a native-only feature is
/// refused, and the path of Flint's that wants one takes the web's way.
#[test]
fn under_strict_webgpu_no_native_only_feature_reaches_the_device_and_flints_own_is_gated() {
    let plain = wgpu::InstanceFlags::default();
    let strict_flags = plain | wgpu::InstanceFlags::STRICT_WEBGPU_COMPLIANCE;
    let strict_instance = instance(strict_flags);
    let Some(strict) = pollster::block_on(gpu_select::request_adapter(&strict_instance, None))
    else {
        gpu_select::skip_without_gpu("no adapter under strict WebGPU mode");
        return;
    };
    let info = strict.get_info();
    eprintln!("strict WebGPU adapter: {} ({:?})", info.name, info.backend);

    // The adapter offers nothing past the web's set
    let web = wgpu::Features::all_webgpu_mask() | EXEMPT;
    let beyond = strict.features() - web;
    assert!(beyond.is_empty(), "strict adapter offers {beyond:?}");

    // The same adapter without the flag offers native-only features
    let native = pollster::block_on(gpu_select::request_adapter(&instance(plain), None))
        .expect("the adapter strict mode found is there without it");
    assert_eq!(native.get_info().name, info.name);
    let native_only = native.features() & wgpu::Features::all_native_mask() & !EXEMPT;
    eprintln!("native-only features it has: {native_only:?}");

    // Asked for every one of them, and for the timestamps Flint's GPU timer
    // and draw times want, a strict device has none of the native-only
    // ones. wgpu-core 30 doesn't fail the request: it takes them out of it
    // (`filter_features_and_limits` before the adapter check), so a path
    // that asks without checking what it got fails at its first use, and
    // one that checks takes its other way. Flint's draw times check
    // (`device.features().contains(DRAW_TIME_FEATURES)`), so under strict
    // mode they are off, as on the web
    let asked = native.features()
        & (native_only | wgpu::Features::TIMESTAMP_QUERY | SceneRenderer::DRAW_TIME_FEATURES);
    let (device, queue) = pollster::block_on(strict.request_device(&wgpu::DeviceDescriptor {
        required_features: asked,
        ..Default::default()
    }))
    .expect("a strict device");
    let kept = device.features() & wgpu::Features::all_native_mask() & !EXEMPT;
    assert!(kept.is_empty(), "a strict device kept {kept:?}");
    assert!(!device
        .features()
        .contains(SceneRenderer::DRAW_TIME_FEATURES));
    assert_eq!(
        flint_render::gpu_timer::GpuTimer::supported(&device),
        native.features().contains(wgpu::Features::TIMESTAMP_QUERY),
        "timestamp queries are WebGPU's, so strict mode keeps them"
    );

    // `LoadOp::DontCare` is native-only too: refused at the pass
    let color = target(&device, FORMAT);
    let view = color.create_view(&Default::default());
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("dont care under strict WebGPU"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    // SAFETY: nothing reads the target; strict mode refuses
                    // the pass before it reaches the GPU
                    load: wgpu::LoadOp::DontCare(unsafe { wgpu::LoadOpDontCare::enabled() }),
                    store: wgpu::StoreOp::Discard,
                },
            })],
            ..Default::default()
        });
    }
    // A pass's error is the encoder's, raised when it is finished
    let _ = encoder.finish();
    let error = pollster::block_on(scope.pop());
    let error = error.expect("DontCare is refused under strict WebGPU mode");
    assert!(
        error.to_string().contains("DontCare") || format!("{error:?}").contains("DontCare"),
        "{error}"
    );

    // And Flint draws a frame on the strict device with no validation error
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut renderer = SceneRenderer::new_headless(
        &device,
        &queue,
        FORMAT,
        SIZE,
        SIZE,
        RendererConfig::default(),
    );
    let depth = target(&device, wgpu::TextureFormat::Depth32Float).create_view(&Default::default());
    renderer.prepare(
        &device,
        &queue,
        &FlintWorld::new(),
        &flint_render::FrameInputs::default(),
    );
    renderer.render_to(&device, &queue, &depth, &Camera::default(), &view);
    let _ = flint_render::wait_for_gpu(&device);
    let error = pollster::block_on(scope.pop());
    assert!(error.is_none(), "{error:?}");
}
