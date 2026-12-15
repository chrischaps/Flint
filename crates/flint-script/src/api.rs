//! The script API (ADR 0116): every function a script can call, declared
//! a module at a time in `api/<module>.rs` through the builder
//! (`api/builder.rs`) into the registry (`api/registry.rs`) that `flint
//! script api` lists. Each function's body reaches the world through the
//! builder's `Call`, never a raw pointer.
//!
//! What a game's extension registers on the Rhai engine itself
//! (`ScriptSystem::rhai_engine_mut`, `PlayerExtension::register_script_api`)
//! is the only undeclared part; `PlayerExtension::declare_script_api`
//! declares into the same registry instead.
//!
//! A module an optional feature owns (`living`, `wooze`, `debug`,
//! `conducted`) isn't declared here: the feature's crate declares it
//! through a [`crate::ScriptModule`] (#698, `crate::module`).

pub mod builder;
mod camera;
mod camera_2d;
mod camera_rig;
#[cfg(test)]
mod camera_rig_tests;
mod chunk;
mod convert;
#[cfg(test)]
mod dash_tests;
mod data;
mod debug_view;
#[cfg(test)]
mod declared_tests;
mod draw;
mod draw_world;
mod entity;
#[cfg(test)]
mod entity_tests;
mod environment;
#[cfg(test)]
mod environment_tests;
mod event;
mod expression;
#[cfg(test)]
mod host_io_tests;
mod input;
mod log;
mod math;
#[cfg(test)]
mod naming_tests;
mod opts;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod overhead;
mod persistence;
mod post_process;
#[cfg(test)]
mod post_process_tests;
mod prefab;
#[cfg(test)]
mod prefab_tests;
mod quality;
pub mod registry;
mod scene;
mod spline;
mod state;
mod style;
mod style_field;
mod test;
mod time;
mod touch;
mod ui;
mod vector;
mod view;

pub use builder::{Call, CallError, CallResult, Func, Module, ScriptApi};
pub use convert::{dynamic_to_toml, map_to_toml, toml_to_dynamic};
pub use registry::ApiRegistry;

/// A call's `mode` and `mask` options, each problem warned once per
/// function and key as the kernel's own options are: what a package's
/// layer call reads (the animation package's `set_anim_layer`, #1620).
pub fn mode_and_mask(
    c: &mut crate::context::ScriptCallContext,
    func: &'static str,
    map: &rhai::Map,
) -> (Option<String>, Option<String>) {
    let o = opts::read_opts(c, func, map, &["mode", "mask"]);
    (o.mode, o.mask)
}

/// Declare the deterministic run's `timestamp()`, which fails (see
/// `ScriptSystem::make_deterministic`).
pub(crate) fn forbid_wall_clock(api: &mut ScriptApi) {
    time::forbid_wall_clock(api);
}

/// Declare Flint's whole script API, module by module.
pub fn register_all(api: &mut ScriptApi, random: &crate::random::ScriptRandom) {
    entity::register(api);
    input::register(api);
    time::register(api);
    // `physics`, `physics_2d` and `nav` are the physics package's modules
    // since #1617 (`flint_physics::player`), declared by the launcher
    camera::register(api);
    camera_rig::register(api);
    post_process::register(api);
    environment::register(api);
    quality::register(api);
    math::register(api);
    vector::register(api);
    random.declare(api);
    event::register(api);
    log::register(api);
    draw::register(api);
    draw_world::register(api);
    view::register(api);
    ui::register(api);
    camera_2d::register(api);
    touch::register(api);
    style::register(api);
    style_field::register(api);
    spline::register(api);
    chunk::register(api);
    prefab::register(api);
    scene::register(api);
    state::register(api);
    persistence::register(api);
    data::register(api);
    expression::register(api);
    debug_view::register(api);
    test::register(api);
}
