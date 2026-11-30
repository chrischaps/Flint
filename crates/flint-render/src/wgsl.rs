//! The core's shared WGSL as a public prelude (ADR 0141 section 7, #1736).
//!
//! WGSL has no include, and `concat!` can't join another crate's
//! constants, so a render feature builds its module once, at
//! [`RenderFeature::build_pipelines`](crate::feature::RenderFeature::build_pipelines):
//! `wgsl::compose(&[wgsl::LIGHTS, wgsl::LIGHT_BINDINGS, .., OWN_WGSL])`, made
//! with `device.create_trusted_shader_module` (#944). The pipeline cache
//! keys by the WGSL's hash, so `FLINT_STYLE_SHADER_DIR` and hot reload work
//! as they do for the core's.
//!
//! **What a feature may import is this list, and nothing else.** It is the
//! vertex side (the transform at group 0, the skinning products, wooze's
//! noise), the lighting (#738: written once), the PBR surface and the two
//! veils' texels. `the_lighting_is_written_once` and its siblings scan the
//! feature crates too, so a feature that pastes `struct LightUniforms`
//! fails. Every loop in a feature's WGSL must end on every input (#945): its
//! modules are trusted code, and loop bounding is off.
//!
//! Each piece is the file the core's own shaders are made of
//! (`wgsl_sources.rs`), so the two can't drift.

/// `LightUniforms` and its lights, `ShadowUniforms`.
pub const LIGHTS: &str = include_str!("lights.wgsl");
/// Bind group 2, bindings 0-3 and the material sampler: the lights, the
/// shadow maps and their uniforms.
pub const LIGHT_BINDINGS: &str = include_str!("light_bindings.wgsl");
/// GGX, Smith, Schlick, `attenuation`, the spot cone, `evaluate_light`.
pub const BRDF: &str = include_str!("brdf.wgsl");
/// The sun's cascades (`shadow_factor`) and the casting spot's and point's maps.
pub const SHADOWS: &str = include_str!("shadows.wgsl");
/// The loops over every light (needs [`BRDF`], [`SHADOWS`]).
pub const DIRECT_LIGHT: &str = include_str!("direct_light.wgsl");
/// One point or spot light at a point, for a look of a feature's own.
pub const LOCAL_LIGHTS: &str = include_str!("local_lights.wgsl");
/// `aces_filmic`, the composite's tonemap.
pub const TONEMAP: &str = include_str!("tonemap.wgsl");
/// The PBR material (group 1) and every fragment stage of a mesh but its
/// entry point.
pub const PBR_SURFACE: &str = include_str!("pbr_surface.wgsl");
/// `TransformUniforms` at group 0 and `world_of` / `clip_of` /
/// `world_normal_of`: the products every depth-matched pass repeats.
pub const MESH_VERTEX: &str = include_str!("mesh_vertex.wgsl");
/// `skin_transform` (a shader binds its own `bone_matrices`).
pub const SKINNING: &str = include_str!("skinning.wgsl");
/// A skinned mesh's vertex stage (#1744): `bone_matrices` at group 3,
/// `SkinnedVertexInput` and `vs_skinned` into the surface's `VertexOutput`
/// (needs [`MESH_VERTEX`], [`SKINNING`] and [`PBR_SURFACE`]): the stage
/// every core pass redraws a skinned mesh through, so a feature's skinned
/// pipelines put each vertex where those passes do.
pub const SKINNED_VERTEX: &str = include_str!("skinned_vertex.wgsl");
/// Shallow wooze's world-space noise (#215).
pub const WOOZE_NOISE: &str = include_str!("wooze_noise.wgsl");
/// The fog veil's texels (#513): `fog_veil_texel`, `fog_veil_light_texel`.
pub const FOG_VEIL: &str = include_str!("fog_veil.wgsl");
/// The style veil's texel (#290): `style_veil_texel`. A `Coverage::Own`
/// feature composes it with [`FOG_VEIL`] for its two veil stages.
pub const COVERAGE: &str = include_str!("coverage.wgsl");
/// The frame's tear (#397, #746): `tear_mask_at(uv, aspect, tear)`, the
/// mask the composite, the style mask, a style's `blend_source = "tear"`
/// and the reality styles all cut along, with the noise under it (`hash2`,
/// `value_noise`, `fbm`; the composite's grain hashes with `hash2`). The
/// tear's `vec4` is `postprocess::tear_params`. Public since #1912, so a
/// style that leaves the kernel (ADR 0143) still tears where the frame does.
pub const TEAR_MASK: &str = include_str!("tear_mask.wgsl");

/// Every piece, by its file's name, for the "written once" tests.
pub const ALL: [(&str, &str); 15] = [
    ("lights.wgsl", LIGHTS),
    ("light_bindings.wgsl", LIGHT_BINDINGS),
    ("brdf.wgsl", BRDF),
    ("shadows.wgsl", SHADOWS),
    ("direct_light.wgsl", DIRECT_LIGHT),
    ("local_lights.wgsl", LOCAL_LIGHTS),
    ("tonemap.wgsl", TONEMAP),
    ("pbr_surface.wgsl", PBR_SURFACE),
    ("mesh_vertex.wgsl", MESH_VERTEX),
    ("skinning.wgsl", SKINNING),
    ("skinned_vertex.wgsl", SKINNED_VERTEX),
    ("wooze_noise.wgsl", WOOZE_NOISE),
    ("fog_veil.wgsl", FOG_VEIL),
    ("coverage.wgsl", COVERAGE),
    ("tear_mask.wgsl", TEAR_MASK),
];

/// A feature's module: the prelude pieces it names, then its own WGSL, in
/// order, one line apart (WGSL lets a module use a name before it declares
/// it, so the order is only for reading).
pub fn compose(parts: &[&str]) -> String {
    let mut out = String::with_capacity(parts.iter().map(|p| p.len() + 1).sum());
    for part in parts {
        out.push_str(part);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A feature's module made of the lit pieces parses and validates.
    #[test]
    fn a_composed_module_validates() {
        let own = r#"
@vertex
fn vs(@location(0) p: vec3<f32>) -> @builtin(position) vec4<f32> {
    return clip_of(world_of(vec4<f32>(p, 1.0)));
}
@fragment
fn fs() -> @location(0) vec4<f32> {
    let c = aces_filmic(lights.ambient_sky.rgb);
    return vec4<f32>(c, 1.0) + fog_veil_texel(0.5, 0.5) * 0.0 + style_veil_texel(0.5) * 0.0;
}
"#;
        let source = compose(&[
            LIGHTS,
            LIGHT_BINDINGS,
            BRDF,
            SHADOWS,
            TONEMAP,
            MESH_VERTEX,
            FOG_VEIL,
            COVERAGE,
            own,
        ]);
        let module = naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::default(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    }

    #[test]
    fn compose_keeps_the_order() {
        assert_eq!(compose(&["a", "b"]), "a\nb\n");
    }
}
