//! The scene a renderer draws (ADR 0118 decision 5, #739): what a host binds
//! once, when a scene loads, so that no host can skip a step of it.
//!
//! - [`SceneBinding::new`] (or [`SceneBinding::over`] a host's own registry)
//!   makes the [`StyleRegistry`] the scene is drawn with: the built-ins, a
//!   game's styles, and the user styles the scene can see (#742). A host
//!   makes one before it reads the scene's `[post_process]`, against
//!   [`SceneBinding::styles`] (a table naming a style it doesn't hold is
//!   dropped), and `bind_scene` hands it to the renderer.
//! - [`SceneRenderer::bind_scene`] gives the renderer the scene's project and
//!   folder, forgets everything per entity and per scene the last one left
//!   (style history, bone buffers and holds, the `[environment]` levers, the
//!   features' scene state), then has each render feature bind the scene
//!   (the grass package's `grass_ground`, #1742). The player, the viewer and `flint render` call it; before #739
//!   each wired these by hand, and the viewer loaded no terrain at all.
//!   The terrain is built by the terrain package since #1615, the scene
//!   binder it registers (#1623), which each host runs next: the renderer
//!   draws the chunks it is handed and links no terrain crate.
//!
//! What changes every frame is [`FrameInputs`](super::FrameInputs), in
//! `frame.rs`.

use super::SceneRenderer;
use crate::stylize::StyleRegistry;
use flint_core::project::AssetScope;
use flint_ecs::FlintWorld;
use flint_schema::{ArchetypeVisual, SchemaRegistry};
use std::collections::HashMap;
use std::path::Path;

/// A scene as a renderer binds it: its project and folder, with the user
/// styles they reach registered. Made once a scene load, before the scene's
/// `[post_process]` is read, and handed to [`SceneRenderer::bind_scene`].
#[derive(Clone, Debug)]
pub struct SceneBinding {
    assets: AssetScope,
    /// The styles the scene is drawn with (#742).
    styles: StyleRegistry,
    style_messages: Vec<String>,
    /// The scene's `[environment]`, whose lighting levers `bind_scene` sets.
    environment: Option<flint_scene::EnvironmentDef>,
    /// Each archetype's placeholder box, from its schema's
    /// `[archetype.<name>.visual]` (#751).
    archetype_visuals: HashMap<String, ArchetypeVisual>,
}

impl SceneBinding {
    /// The scene whose project and folder `assets` names, drawn with the
    /// kernel's styles alone: a registry with no style source, so no style
    /// file loads (#1929). A host whose packages bring a source (user
    /// styles, ADR 0112) binds [`over`](Self::over) its base registry,
    /// which loads every style file the project's search lists from there
    /// (ADR 0114), the nearest of a name winning. What went wrong is in
    /// [`style_messages`](Self::style_messages), for the host to say.
    pub fn new(assets: AssetScope) -> Self {
        Self::over(assets, &StyleRegistry::new())
    }

    /// [`new`](Self::new) over `base`, a host's registry (#742): its
    /// built-ins and game styles (#419), with this scene's user styles in
    /// place of any `base` held. A style `base` loaded from the same
    /// unchanged file is shared, so its built pass is kept.
    pub fn over(assets: AssetScope, base: &StyleRegistry) -> Self {
        let (styles, style_messages) = base.for_scene(&assets);
        Self {
            assets,
            styles,
            style_messages,
            environment: None,
            archetype_visuals: HashMap::new(),
        }
    }

    /// The archetypes the scene's entities were made from, in `schemas`:
    /// the box each one's `bounds` draws as when it has nothing else to
    /// draw, its `[archetype.<name>.visual]` (#751). The renderer names no
    /// archetype, so without this every placeholder box is grey.
    pub fn with_archetypes(mut self, schemas: &SchemaRegistry) -> Self {
        self.archetype_visuals = schemas
            .archetypes()
            .into_iter()
            .filter_map(|archetype| Some((archetype.name.clone(), archetype.visual?)))
            .collect();
        self
    }

    /// The scene's `[environment]` table: its `shadows` and
    /// `default_lights` (#627), hemisphere ambient, diffuse wrap,
    /// Oren-Nayar and sheen, set by `bind_scene` over the built-ins. None,
    /// or a key left out, is the built-in. Its skybox is the host's.
    pub fn with_environment(mut self, environment: Option<&flint_scene::EnvironmentDef>) -> Self {
        self.environment = environment.cloned();
        self
    }

    /// [`new`](Self::new) for the scene file at `scene_path`, its project
    /// found from there.
    pub fn for_scene(scene_path: &Path) -> Self {
        Self::new(AssetScope::for_scene(scene_path))
    }

    /// The scene's project and folder.
    pub fn assets(&self) -> &AssetScope {
        &self.assets
    }

    /// What registering the scene's user styles had to say: one line each.
    pub fn style_messages(&self) -> &[String] {
        &self.style_messages
    }

    /// The same scene over `base` (#742): its user styles loaded again
    /// against `base` (one unchanged since is shared), so a host that binds
    /// a scene again after a hot reload keeps what the reload brought.
    pub fn restyled(mut self, base: &StyleRegistry) -> Self {
        let (styles, messages) = base.for_scene(&self.assets);
        self.styles = styles;
        self.style_messages = messages;
        self
    }

    /// The registry the scene is drawn with: read its `[post_process]`
    /// against this (`post_process_config_from_def`).
    pub fn styles(&self) -> &StyleRegistry {
        &self.styles
    }
}

/// What [`SceneRenderer::bind_scene`] made of the scene's world, lent to
/// the packages' scene binders. Empty since #1742: the grass it held is
/// the grass package's render feature's own (`GrassFeature::bound`).
#[derive(Default)]
#[non_exhaustive]
pub struct BoundScene {}

impl SceneRenderer {
    /// Bind the scene `binding` names, whose world is `world`, in place of
    /// whatever the last one left (ADR 0118 decision 5, #739). Call it once a
    /// scene load, after the world is loaded and before its first frame is
    /// prepared; a host's own lever overrides (a flag, a panel) go after it.
    /// In order:
    ///
    /// 1. the project and folder fonts, glyph sets, palettes and looks are
    ///    found from ([`set_asset_scope`](Self::set_asset_scope));
    /// 2. no style history (#277), no bone buffers or motion holds (entity
    ///    ids are never reused, so the last scene's are garbage), and the
    ///    built-in ambient and lighting levers, then the scene's
    ///    `[environment]` over them ([`SceneBinding::with_environment`]),
    ///    and the archetypes' placeholder boxes in place of the last
    ///    scene's ([`SceneBinding::with_archetypes`]);
    /// 3. each render feature's share of the scene (`bind_scene`: the grass
    ///    package's `grass_ground`, #1742). The terrain is the packages'
    ///    scene binders', which the host runs next (#1615, #1623), and which
    ///    masks its chunks when the entity is styled (#310); what grows on
    ///    its ground comes after them (the grass package's `[with.terrain]`
    ///    part, unless a `grass_ground`'s is in, ADR 0089).
    pub fn bind_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        world: &FlintWorld,
        binding: &SceneBinding,
    ) -> BoundScene {
        flint_core::scope!("bind_scene");
        self.set_asset_scope(binding.assets.clone());
        self.styles = binding.styles.clone();
        // A user style's component has no schema file for the loader to
        // check it against (it loads at run time), so it is checked here
        // against the schema its descriptor makes (#556): a misspelt field,
        // a wrong type, an unknown choice, a value past its range (#492)
        for warning in crate::stylize::component_schema::user_style_component_warnings(
            world,
            &self.styles,
            &binding.assets.project.allow,
            None,
        ) {
            tracing::warn!("{warning}");
        }
        // A new scene's first frame follows on from nothing: no style
        // history, and its light metered afresh, not adapted to from the
        // last scene's (#1891)
        self.reset_style_history();
        self.clear_motion_holds();
        self.reset_ambient();
        self.set_scene_shadows(true);
        self.set_default_lights(true);
        self.lights.forget_warnings();
        // A new scene says its own styles' dropped entities (#740)
        crate::stylize::variant_table::forget_dropped();
        if let Some(env) = &binding.environment {
            self.set_environment(env);
        }
        self.archetype_visuals = binding.archetype_visuals.clone();
        // Each render feature's share of the scene (ADR 0141 section 8)
        self.bind_features(device, queue, world);
        BoundScene {}
    }
}

impl SceneRenderer {
    /// A scene's `[environment]` levers, over the built-ins: no shadows and
    /// no built-in lights where it says so (#627), and each lever it names.
    fn set_environment(&mut self, env: &flint_scene::EnvironmentDef) {
        self.set_scene_shadows(env.casts_shadows());
        self.set_default_lights(env.uses_default_lights());
        if env.ambient_sky.is_some() || env.ambient_ground.is_some() {
            self.set_ambient(
                env.ambient_sky
                    .unwrap_or(crate::LightUniforms::DEFAULT_AMBIENT_SKY),
                env.ambient_ground
                    .unwrap_or(crate::LightUniforms::DEFAULT_AMBIENT_GROUND),
            );
        }
        if let Some(wrap) = env.diffuse_wrap {
            self.set_diffuse_wrap(wrap);
        }
        if let Some(oren) = env.oren_nayar {
            self.set_oren_nayar(oren);
        }
        if let Some(strength) = env.sheen_strength {
            self.set_sheen(env.sheen_color.unwrap_or([1.0; 3]), strength);
        }
        if env.water_absorption.is_some() || env.water_surface.is_some() {
            let none = crate::Water::default();
            self.set_water(crate::Water {
                absorption: env.water_absorption.unwrap_or(none.absorption),
                surface: env.water_surface,
                caustics: env.caustics.unwrap_or(none.caustics),
                caustics_scale: env.caustics_scale.unwrap_or(none.caustics_scale),
                caustics_speed: env.caustics_speed.unwrap_or(none.caustics_speed),
                caustics_depth: env.caustics_depth.unwrap_or(none.caustics_depth),
            });
        }
    }
}
