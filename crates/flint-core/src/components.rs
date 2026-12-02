//! Engine component name constants.
//!
//! Use these instead of bare string literals so the compiler catches typos.
//! A feature crate owns the names of its own components (#754, #1330):
//! `flint_geometry::components` (ocean, water body, splines),
//! `flint_wooze::components` (shallow wooze), `flint_living::components`
//! (living props), `flint_music::components` (the music session) and
//! `flint_sprite::components` (the 2D UI's anchors, fills and parallax), so
//! adding one rebuilds that crate's readers, not the engine. A player built
//! without living props or music writes the names it says so by itself
//! (`flint-player`'s `missing_features.rs`).

// --- Spatial ---
pub const TRANSFORM: &str = "transform";

// --- Rendering ---
pub const MATERIAL: &str = "material";
/// Per-glTF-material base-colour overrides (`{ <material name> = [r,g,b(,a)] }`),
/// honoured on the entity or any ancestor. See `SceneRenderer::ecs_material_override`.
pub const MATERIAL_OVERRIDES: &str = "material_overrides";
pub const MODEL: &str = "model";
pub const BOUNDS: &str = "bounds";
/// The sprite package's component (#1665), by the kernel's name for it: the
/// one spelling the kernel's readers of its `texture` use (the texture
/// loads, the player's late and missing textures, `flint check`'s asset
/// fields) and the packages that read a sprite's size or rect (physics,
/// flipbook).
pub const SPRITE: &str = "sprite";
pub const LIGHT: &str = "light";
/// `visibility { visible = false }` keeps an entity and its descendants out of
/// every draw, shadow, light and ray target (#628). See `FlintWorld::hidden_entities`.
pub const VISIBILITY: &str = "visibility";
/// `motion_hold { rate = 12 }` draws an entity and its descendants on ticks,
/// `rate` a second, as a rotoscoped film holds its drawings (#405). Only what
/// the renderer draws is held. See `flint_render::motion_hold`.
pub const MOTION_HOLD: &str = "motion_hold";

// --- Scripting & interaction ---
pub const SCRIPT: &str = "script";
pub const INTERACTABLE: &str = "interactable";

// --- Animation ---
pub const ANIMATOR: &str = "animator";
pub const SKELETON: &str = "skeleton";
pub const SPRITE_ANIMATOR: &str = "sprite_animator";
pub const IK_TWO_BONE: &str = "ik_two_bone";

// --- Physics ---
// `rigidbody` and `collider` are `flint_physics::components`', and
// `character_controller` is `flint_first_person::components`' (#1688): the
// kernel names none of them. `joint` stays while flint-script's
// `set_joint_target` and `get_joint_target` read it.
pub const JOINT: &str = "joint";

// --- Audio ---
pub const AUDIO_SOURCE: &str = "audio_source";
pub const AUDIO_TRIGGER: &str = "audio_trigger";

// --- Particles ---
pub const PARTICLE_EMITTER: &str = "particle_emitter";
pub const PARTICLE_EFFECT: &str = "particle_effect";

// --- Grass ---
// `terrain` is `flint_terrain::components`' (#1680): the kernel names it nowhere.
/// Compute grass on a game's own ground: a mask over a rectangle (ADR 0089).
pub const GRASS_GROUND: &str = "grass_ground";

// --- Skeletal probes ---
pub const BONE_PROBE: &str = "bone_probe";

// --- Procedural sky ---
pub const SKY: &str = "sky";

// --- UI ---
/// The sprite package's 2D text (#1665), by the kernel's name for it: the
/// renderer loads the fonts it names with the scene's textures
/// (`SceneRenderer::load_ui_font`). Its anchors, fills and parallax are
/// `flint_sprite::components`'.
pub const UI_TEXT: &str = "ui_text";
