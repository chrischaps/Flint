//! The `ocean` module: the scene ocean's surface, sampled from the same
//! Gerstner spectrum the ocean's render feature displaces vertices with
//! (`flint_geometry::ocean` is the one source, and `total_time` is the clock
//! the player hands the renderer as its look clock). ADR 0116. The ocean
//! package's since #1741 (it was flint-script's): enabled in every scene the
//! package is in, by its subsystem.
//!
//! The spectrum is cached, and made again only when the `ocean`
//! component's parameters change. Without an ocean every sample is the
//! flat sea: height 0, velocity 0, normal straight up.

use flint_ecs::FlintWorld;
use flint_geometry::ocean::{OceanParams, WaveSpectrum};
use flint_script::api::builder::kind::{Map as MapKind, Num};
use flint_script::api::Module;
use flint_script::ScriptModule;
use rhai::{Dynamic, Map};
use std::sync::{Arc, Mutex};

/// The spectrum the module samples, kept across calls.
type SpectrumCache = Arc<Mutex<Option<WaveSpectrum>>>;

/// The first `ocean` component's parameters, or `None` without one.
pub(crate) fn scene_ocean(world: &FlintWorld) -> Option<OceanParams> {
    let id = world
        .entities_with_component(crate::components::OCEAN)
        .iter()
        .next()
        .copied()?;
    let view = world.view(id, crate::components::OCEAN);
    view.exists().then(|| OceanParams::from_component(&view))
}

/// `f` of the spectrum for `params`, made again only when they changed.
fn sample<R>(cache: &SpectrumCache, params: &OceanParams, f: impl FnOnce(&WaveSpectrum) -> R) -> R {
    let mut cached = cache.lock().unwrap_or_else(|e| e.into_inner());
    if cached.as_ref().is_none_or(|s| &s.params != params) {
        *cached = Some(WaveSpectrum::generate(params));
    }
    f(cached.as_ref().expect("made just above"))
}

/// The module's name.
pub const MODULE: &str = "ocean";

/// The `ocean` module, declared by the package and enabled by its
/// subsystem, which every scene has.
pub struct OceanModule;

pub static OCEAN_MODULE: OceanModule = OceanModule;

impl ScriptModule for OceanModule {
    fn name(&self) -> &'static str {
        MODULE
    }

    fn enabled_when(&self) -> &'static str {
        "the ocean package is in the build (every scene)"
    }

    fn declare(&self, m: &mut Module<'_>) {
        declare(m);
    }
}

fn declare(m: &mut Module<'_>) {
    let cache: SpectrumCache = Arc::new(Mutex::new(None));

    let c = cache.clone();
    m.func(
        "ocean_height",
        "The ocean surface's height at world (x, z), as drawn this frame.",
    )
    .arg("x", Num)
    .arg("z", Num)
    .returns(Num, "metres; 0.0 without an ocean")
    .run(move |call, (x, z)| {
        let t = call.ctx_ref().total_time;
        let Some(params) = call.ctx_ref().try_world().and_then(scene_ocean) else {
            return 0.0;
        };
        sample(&c, &params, |s| {
            s.sample_height(x as f32, z as f32, t) as f64
        })
    });

    let c = cache.clone();
    m.func(
        "ocean_velocity_y",
        "The ocean surface's vertical velocity at world (x, z): the impact signal beside ocean_height.",
    )
    .arg("x", Num)
    .arg("z", Num)
    .returns(Num, "m/s; 0.0 without an ocean")
    .run(move |call, (x, z)| {
        let t = call.ctx_ref().total_time;
        let Some(params) = call.ctx_ref().try_world().and_then(scene_ocean) else {
            return 0.0;
        };
        sample(&c, &params, |s| {
            s.sample_velocity_y(x as f32, z as f32, t) as f64
        })
    });

    m.func(
        "ocean_normal",
        "The ocean surface's normal at world (x, z).",
    )
    .arg("x", Num)
    .arg("z", Num)
    .returns(MapKind, "#{x, y, z}; #{0, 1, 0} without an ocean")
    .run(move |call, (x, z)| {
        let t = call.ctx_ref().total_time;
        let n = match call.ctx_ref().try_world().and_then(scene_ocean) {
            Some(params) => sample(&cache, &params, |s| s.sample_normal(x as f32, z as f32, t)),
            None => [0.0, 1.0, 0.0],
        };
        let mut map = Map::new();
        map.insert("x".into(), Dynamic::from(n[0] as f64));
        map.insert("y".into(), Dynamic::from(n[1] as f64));
        map.insert("z".into(), Dynamic::from(n[2] as f64));
        map
    });
}

#[cfg(test)]
mod tests;
