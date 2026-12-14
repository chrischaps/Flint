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
//! noise), the lighting (#738: written once), the PBR surface, and the style
//! frame's fragment contract: [`COVERAGE`]'s veil stages and [`ALBEDO`]'s
//! albedo stage, which draw from the answers a module gives (`coverage_of`,
//! `light_coverage_of`, `albedo_of`; #1914). `the_lighting_is_written_once`
//! and its siblings scan the feature crates too, so a feature that pastes
//! `struct LightUniforms` fails, and `scripts/package-names-check.py` rule 6
//! fails a feature's shader that names a stage or texel of the frame's. Every loop in a feature's WGSL must end on every input (#945): its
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
/// `light_at(world_pos, view_depth)`: everything arriving at a point with no
/// surface (#2314), one shadow tap a light, callable from a vertex stage
/// (needs [`LIGHT_BINDINGS`], [`BRDF`], [`SHADOWS`]). What a particle takes
/// at its centre.
pub const LIGHT_AT: &str = include_str!("light_at.wgsl");
/// `aces_filmic`, the composite's tonemap.
pub const TONEMAP: &str = include_str!("tonemap.wgsl");
/// The PBR material (group 1), the lit surface (`shade`), and a mesh's
/// answers to [`COVERAGE`] and [`ALBEDO`] (`coverage_of`,
/// `light_coverage_of`, `albedo_of`): compose those two after it for a
/// mesh's veil and albedo stages.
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
/// The fog veil's texels (#513): `fog_veil_texel`, `fog_veil_light_texel`,
/// which [`COVERAGE`]'s fog stages write (a feature calls neither itself).
pub const FOG_VEIL: &str = include_str!("fog_veil.wgsl");
/// The veils' fragment stages (#290, #513, #1914): `fs_veil`,
/// `fs_veil_light`, `fs_fog_veil`, `fs_fog_veil_light`, over the module's
/// `VertexOutput` (with `clip_position`) and its answers `coverage_of(in)`
/// and `light_coverage_of(in)`, each in [0, 1] (needs [`FOG_VEIL`]). The
/// core's meshes and a `Coverage::Own` feature draw their veils through
/// these, so what a veil pixel means is the style frame's, written once.
pub const COVERAGE: &str = include_str!("coverage.wgsl");
/// The style albedo's stage (#869, #1914): `fs_albedo`, over the module's
/// `VertexOutput` and its answer `albedo_of(in) -> vec3<f32>`.
pub const ALBEDO: &str = include_str!("albedo.wgsl");
/// The frame's tear (#397, #746): `tear_mask_at(uv, aspect, tear)`, the
/// mask the composite, the style mask, a style's `blend_source = "tear"`
/// and the reality styles all cut along, with the noise under it (`hash2`,
/// `value_noise`, `fbm`; the composite's grain hashes with `hash2`). The
/// tear's `vec4` is `postprocess::tear_params`. Public since #1912, so a
/// style that leaves the kernel (ADR 0143) still tears where the frame does.
pub const TEAR_MASK: &str = include_str!("tear_mask.wgsl");

/// The dithered handover at a distance (#1892): `lod_fade_amount` and
/// `lod_dither`, which the core's faded instanced copies test one way and a
/// feature's impostors the other, so a pixel is one side's or the other's.
pub const LOD_FADE: &str = include_str!("lod_fade.wgsl");

/// Every piece, by its file's name, for the "written once" tests.
pub const ALL: [(&str, &str); 18] = [
    ("lights.wgsl", LIGHTS),
    ("light_bindings.wgsl", LIGHT_BINDINGS),
    ("brdf.wgsl", BRDF),
    ("shadows.wgsl", SHADOWS),
    ("direct_light.wgsl", DIRECT_LIGHT),
    ("local_lights.wgsl", LOCAL_LIGHTS),
    ("light_at.wgsl", LIGHT_AT),
    ("tonemap.wgsl", TONEMAP),
    ("pbr_surface.wgsl", PBR_SURFACE),
    ("mesh_vertex.wgsl", MESH_VERTEX),
    ("skinning.wgsl", SKINNING),
    ("skinned_vertex.wgsl", SKINNED_VERTEX),
    ("wooze_noise.wgsl", WOOZE_NOISE),
    ("fog_veil.wgsl", FOG_VEIL),
    ("coverage.wgsl", COVERAGE),
    ("albedo.wgsl", ALBEDO),
    ("tear_mask.wgsl", TEAR_MASK),
    ("lod_fade.wgsl", LOD_FADE),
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

    /// A feature's module made of the lit pieces and the frame's stages
    /// parses and validates: it answers the contract, and the stages are
    /// [`COVERAGE`]'s and [`ALBEDO`]'s.
    #[test]
    fn a_composed_module_validates() {
        let own = r#"
struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) shade: f32,
};
@vertex
fn vs(@location(0) p: vec3<f32>) -> VertexOutput {
    var out: VertexOutput;
    out.clip_position = clip_of(world_of(vec4<f32>(p, 1.0)));
    out.shade = 0.5;
    return out;
}
@fragment
fn fs(in: VertexOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(aces_filmic(lights.ambient_sky.rgb), 1.0);
}
fn coverage_of(in: VertexOutput) -> f32 {
    return in.shade;
}
fn light_coverage_of(in: VertexOutput) -> f32 {
    return in.shade * 0.5;
}
fn albedo_of(in: VertexOutput) -> vec3<f32> {
    return vec3<f32>(in.shade);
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
            ALBEDO,
            own,
        ]);
        let module = naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        let fragment: Vec<&str> = module
            .entry_points
            .iter()
            .filter(|e| e.stage == naga::ShaderStage::Fragment)
            .map(|e| e.name.as_str())
            .collect();
        for stage in [
            "fs_veil",
            "fs_veil_light",
            "fs_fog_veil",
            "fs_fog_veil_light",
            "fs_albedo",
        ] {
            assert!(fragment.contains(&stage), "{stage} missing: {fragment:?}");
        }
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
