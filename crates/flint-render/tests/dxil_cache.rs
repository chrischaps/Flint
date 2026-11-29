//! DX12's DXIL cache, end to end on a real device (#1355).
//!
//! A compute shader is built on a fresh DX12 device four times, each on a
//! device of its own (wgpu-hal keeps its own in-memory cache a device, so
//! only a new device asks DXC again): the first compiles and stores, the
//! second takes the stored DXIL and runs it, a changed WGSL compiles again,
//! and so does another driver. Each run's numbers are read back, so a
//! stored entry that came back wrong fails here, not in a picture.
//!
//! This binary makes its own devices instead of `tests/shared_gpu`'s one:
//! the point is a device that has never compiled the shader. They are made
//! one after another on one thread, each dropped before the next, on DX12
//! only (the shared harness exists for NVIDIA's Vulkan driver, #598).
//! One test, so the process-wide counts are its own.

#![cfg(all(
    feature = "static-dxc",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
#![allow(clippy::disallowed_methods)] // its own devices, waits and a temp folder

use std::sync::Arc;

use flint_render::dxil_cache::DiskStore;
use flint_render::gpu_select;
use mach_dxcompiler_rs::cache::{self, Stats};
use wgpu::util::DeviceExt;

const N: u32 = 64;

fn shader(factor: u32) -> String {
    format!(
        "@group(0) @binding(0) var<storage, read_write> out: array<u32>;\n\
         @compute @workgroup_size(64)\n\
         fn main(@builtin(global_invocation_id) id: vec3<u32>) {{\n\
             out[id.x] = id.x * {factor}u + 1u;\n\
         }}\n"
    )
}

/// A DX12 instance compiling with the linked DXC, made after the store is
/// set (the compiler takes it when made).
fn instance() -> wgpu::Instance {
    wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::DX12,
        flags: wgpu::InstanceFlags::default(),
        backend_options: wgpu::BackendOptions {
            dx12: wgpu::Dx12BackendOptions {
                shader_compiler: wgpu::Dx12Compiler::StaticDxc,
                ..Default::default()
            },
            ..Default::default()
        },
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    })
}

/// Build `wgsl` on a new device, run it, and give back what it wrote and
/// what the cache did meanwhile. `None` with no DX12 adapter.
fn run(store: &DiskStore, wgsl: &str, driver: Option<&str>) -> Option<(Vec<u32>, Stats)> {
    let instance = instance();
    let adapter = pollster::block_on(gpu_select::request_adapter(&instance, None))?;
    let mut info = adapter.get_info();
    if let Some(d) = driver {
        info.driver = d.to_string();
    }
    store.set_adapter(&info);
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;

    let before = cache::stats();
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("dxil cache test"),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("dxil cache test"),
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let after = cache::stats();

    let bytes = (N * 4) as u64;
    let out = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: &vec![0u8; bytes as usize],
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
    });
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: out.as_entire_binding(),
        }],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(N / 64, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&out, 0, &read, 0, bytes);
    queue.submit([encoder.finish()]);
    read.slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.unwrap());
    flint_render::wait_for_gpu(&device).expect("the GPU finished");
    let values: Vec<u32> = read
        .slice(..)
        .get_mapped_range()
        .unwrap()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect();
    let delta = Stats {
        hits: after.hits - before.hits,
        misses: after.misses - before.misses,
        stored: after.stored - before.stored,
        uncached: after.uncached - before.uncached,
    };
    Some((values, delta))
}

fn expected(factor: u32) -> Vec<u32> {
    (0..N).map(|i| i * factor + 1).collect()
}

#[test]
fn a_second_device_runs_the_stored_dxil_and_a_change_compiles_again() {
    let dir = std::env::temp_dir().join(format!("flint-dxil-cache-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Arc::new(DiskStore::new(dir.clone()));
    cache::set_store(Some(store.clone()));
    let start = cache::stats();

    let Some((first, compiled)) = run(&store, &shader(3), None) else {
        cache::set_store(None);
        gpu_select::skip_without_gpu("no DX12 adapter");
        return;
    };
    assert_eq!(first, expected(3));
    assert_eq!(compiled.hits, 0, "a new folder has nothing: {compiled:?}");
    assert!(
        compiled.misses >= 1 && compiled.stored == compiled.misses,
        "{compiled:?}"
    );
    assert!(
        store.flush(std::time::Duration::from_secs(30)),
        "the writer kept up"
    );
    // wgpu-core builds shaders of its own with a device (indirect draw
    // validation), so the folder holds those too: one file a compile
    let files = std::fs::read_dir(&dir).unwrap().count() as u64;
    assert_eq!(
        files,
        cache::stats().stored - start.stored,
        "one file a compile"
    );

    let (again, from_disk) = run(&store, &shader(3), None).unwrap();
    assert_eq!(again, expected(3), "the stored DXIL runs as compiled");
    assert_eq!(from_disk.misses, 0, "DXC not run: {from_disk:?}");
    assert_eq!(from_disk.hits, compiled.misses, "every compile from disk");

    let (edited, changed) = run(&store, &shader(5), None).unwrap();
    assert!(store.flush(std::time::Duration::from_secs(30)));
    assert_eq!(
        edited,
        expected(5),
        "a changed WGSL never takes the old entry"
    );
    assert!(changed.misses >= 1 && changed.hits == 0, "{changed:?}");

    let (other, driver) = run(&store, &shader(3), Some("0.0.0.1-test")).unwrap();
    assert_eq!(other, expected(3));
    assert!(
        driver.misses >= 1 && driver.hits == 0,
        "another driver compiles: {driver:?}"
    );

    assert!(store.flush(std::time::Duration::from_secs(30)));
    cache::set_store(None);
    let _ = std::fs::remove_dir_all(&dir);
}
