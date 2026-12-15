//! The `trail` package's player part: what the game's flint-player lists.
//!
//! [`Trails`], a subsystem every scene has (a script may give an entity a
//! `trail` at any time): once the frame's scripts and physics have moved
//! everything, it feeds each `trail` entity's place to the scene's
//! [`TrailStore`] and lends the store to the frame's renderer. Trails run
//! on the game clock, so a paused game's ribbons hang where they were.
//!
//! A script may ask for the ribbons up to a game time only
//! (`set_trail_reveal`): the scene's store holds that ([`Reveal`]), so the
//! next scene, with its new store, starts at everything again. Ribbons are
//! fed and kept as ever while one is on. `trail_time()` is the time the
//! trails were last fed at, which is what the newest point's `birth` is.
//!
//! A chunk's entities unloading take their ribbons with them, kept ones too
//! (`chunk_unloading`); a scene's reload or a transition drops the store
//! with the subsystem. A ribbon that reaches its `max_points` drops its
//! oldest points, which is said once by entity. Each feed leaves a
//! [`TrailReadout`] in the run's resources for the F3 Trails panel.

mod panel;

use crate::render::TrailFeature;
use crate::store::{Reveal, TrailBlend, TrailStore, TrailStyle};
use crate::TRAIL;
use flint_core::EntityId;
use flint_package::{FrameCtx, Lasts, Package, Registry, SceneCtx, Stage, StageCtx, Subsystem};
use flint_render::FrameInputs;
use flint_script::api::builder::kind::{Entity, Int, Num};
use flint_script::api::Module;
use flint_script::context::ScriptCommand;
use flint_script::{ModuleCommand, ScriptModule};
use std::collections::{HashMap, HashSet};

/// The `trail` package (`packages/trail/package.toml`).
pub static PACKAGE: TrailPackage = TrailPackage;

pub struct TrailPackage;

impl Package for TrailPackage {
    fn name(&self) -> &'static str {
        "trail"
    }

    /// Its subsystem's builder, its script module and its render feature
    /// (which the command line's hosts copy from here).
    fn register(&self, registry: &mut Registry) {
        registry
            .named_subsystem("trail", for_scene)
            .script_modules(&[&MODULE])
            .render_feature(TrailFeature::make);
        if let Some(panels) = registry.point_mut::<flint_package::panels::ScenePanels>() {
            panels.0.push(("trail", panel::for_scene));
        }
    }
}

/// What a `trail` call asks of the scene's trails.
#[derive(Debug, Clone, PartialEq)]
enum Ask {
    Cut(EntityId),
    Clear,
    Reveal(Reveal),
}

/// What the module's getters read, set each frame.
#[derive(Default)]
struct Counts {
    points: i64,
    /// The game time the trails were last fed at; 0 before the first.
    fed_at: f64,
}

/// What the scene's trails hold, as of the last feed: the F3 panel's rows,
/// in the run's resources.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrailReadout {
    /// Ribbons, ended ones still showing included.
    pub strands: usize,
    /// Points every ribbon holds together.
    pub points: usize,
    /// The strips drawn.
    pub draws: usize,
    /// The vertex arena's bytes: what the renderer's buffer holds.
    pub arena_bytes: usize,
    /// The entities whose ribbon has reached its `max_points`, by name.
    pub capped: Vec<String>,
}

/// The scene's trails.
pub struct Trails {
    store: TrailStore,
    /// The game time last fed, so a paused frame lays nothing.
    fed_at: f64,
    styles: HashMap<u64, TrailStyle>,
    /// Owners already said to be dropping their oldest points.
    capped: HashSet<u64>,
    /// Their names, for the panel.
    capped_names: Vec<String>,
}

fn for_scene(_: &mut SceneCtx) -> Option<Box<dyn Subsystem>> {
    Some(Box::new(Trails {
        store: TrailStore::new(),
        fed_at: f64::NEG_INFINITY,
        styles: HashMap::new(),
        capped: HashSet::new(),
        capped_names: Vec::new(),
    }))
}

/// A `trail` component as its schema declares it.
fn style_of(view: &flint_ecs::ComponentView<'_>) -> TrailStyle {
    let d = TrailStyle::default();
    let spacing = view.f32("spacing", d.spacing).max(0.01);
    TrailStyle {
        color: view.color("color", d.color),
        color_end: view.color("color_end", d.color_end),
        width: view.f32("width", d.width).max(0.0),
        width_end: view.f32("width_end", d.width_end).max(0.0),
        lifetime: view.f32("lifetime", d.lifetime).max(0.01),
        keep: view.bool("keep", d.keep),
        brightness: view.f32("brightness", d.brightness).max(0.0),
        min_pixels: view.f32("min_pixels", d.min_pixels).max(0.0),
        blend: match view.choice("blend", &["additive", "alpha"], "additive") {
            "alpha" => TrailBlend::Alpha,
            _ => TrailBlend::Additive,
        },
        spacing,
        max_spacing: view.opt_f32("max_spacing").unwrap_or(spacing).max(spacing),
        max_points: view.i64("max_points", d.max_points as i64).max(2) as usize,
    }
}

/// Where a trail leaves its entity: `offset`, in the entity's own space,
/// through the matrix it is drawn with.
fn place(m: &[[f32; 4]; 4], offset: [f32; 3]) -> [f32; 3] {
    let [x, y, z] = offset;
    [
        m[0][0] * x + m[1][0] * y + m[2][0] * z + m[3][0],
        m[0][1] * x + m[1][1] * y + m[2][1] * z + m[3][1],
        m[0][2] * x + m[1][2] * y + m[2][2] * z + m[3][2],
    ]
}

impl Trails {
    fn feed(&mut self, ctx: &mut StageCtx) {
        let now = ctx.clock.total_time;
        if now == self.fed_at {
            return;
        }
        // A clock that went back (a scene restarted in place) starts over
        if now < self.fed_at {
            self.store.clear();
        }
        self.fed_at = now;
        self.store.begin(now as f32);
        self.styles.clear();
        let world = &*ctx.world;
        let ids = world.entities_with_component(TRAIL);
        let hidden = if ids.is_empty() {
            Default::default()
        } else {
            world.hidden_entities()
        };
        for &id in ids {
            let view = world.view(id, TRAIL);
            let style = style_of(&view);
            let laying = view.bool("emitting", true) && !hidden.contains(&id);
            // Every ribbon it has laid is drawn its way, laying or not
            self.styles.insert(id.raw(), style);
            let matrix = laying.then(|| world.drawn_matrix(id)).flatten();
            match matrix {
                Some(m) => {
                    let at = place(&m, view.vec3("offset", [0.0; 3]));
                    self.store.feed(id.raw(), at, &style);
                }
                None => self.store.cut(id.raw()),
            }
        }
        let styles = &self.styles;
        // An entity that is gone lays no more; what it laid fades or stays
        self.store.cut_unseen(&|owner| styles.contains_key(&owner));
        self.store.restyle(&|owner| styles.get(&owner).copied());
        self.store.settle();
        for owner in self.store.take_capped() {
            if self.capped.insert(owner) {
                let name = world
                    .get_name(EntityId::from_raw(owner))
                    .unwrap_or("?")
                    .to_string();
                let cap = self.styles.get(&owner).map_or(0, |s| s.max_points);
                tracing::warn!(
                    target: "trail",
                    "entity '{name}' trail: its ribbon has reached max_points ({cap}), so its oldest points are dropping; raise trail.max_points to keep more"
                );
                self.capped_names.push(name);
            }
        }
        ctx.resources.insert(TrailReadout {
            strands: self.store.strand_count(),
            points: self.store.point_count(),
            draws: self.store.draws().len(),
            arena_bytes: self.store.arena_bytes(),
            capped: self.capped_names.clone(),
        });
        let points = self.store.point_count() as i64;
        ctx.script.with_module_state(|c: &mut Counts| {
            c.points = points;
            c.fed_at = now;
        });
    }
}

impl Subsystem for Trails {
    fn name(&self) -> &'static str {
        "trail"
    }

    fn lasts(&self) -> Lasts {
        Lasts::Scene
    }

    fn script_modules(&self) -> &[&'static str] {
        &["trail"]
    }

    /// After the frame's scripts, physics and script commands have moved
    /// everything: each trail's entity is where the frame draws it.
    fn update(&mut self, stage: Stage, ctx: &mut StageCtx) {
        if stage == Stage::PostPhysics {
            self.feed(ctx);
        }
    }

    /// A chunk's entities take their ribbons with them, kept ones too: the
    /// chunk is gone, and a kept ribbon would otherwise hang there for the
    /// rest of the scene.
    fn chunk_unloading(&mut self, ids: &[EntityId], _: &mut SceneCtx) {
        let gone: HashSet<u64> = ids.iter().map(|id| id.raw()).collect();
        self.store.forget(&|owner| gone.contains(&owner));
        for owner in &gone {
            self.styles.remove(owner);
            self.capped.remove(owner);
        }
    }

    fn script_command(&mut self, command: &ScriptCommand, _: &mut StageCtx) -> bool {
        let ScriptCommand::Module(command) = command else {
            return false;
        };
        match command.payload::<Ask>() {
            Some(Ask::Cut(id)) => self.store.cut(id.raw()),
            Some(Ask::Clear) => {
                self.store.clear();
            }
            Some(Ask::Reveal(reveal)) => self.store.set_reveal(*reveal),
            None => return false,
        }
        true
    }

    fn frame_inputs<'s>(&'s self, _: &FrameCtx, inputs: &mut FrameInputs<'s>) {
        inputs.features.give(&self.store);
    }
}

/// Queue a reveal for the scene's trails.
fn reveal(call: &mut flint_script::api::builder::Call, until: f64, glow: f64) {
    call.ctx()
        .commands
        .push(ScriptCommand::Module(ModuleCommand::new(
            "set_trail_reveal",
            Ask::Reveal(Reveal::up_to(until, glow)),
        )));
}

struct TrailModule;

static MODULE: TrailModule = TrailModule;

impl ScriptModule for TrailModule {
    fn name(&self) -> &'static str {
        "trail"
    }

    fn enabled_when(&self) -> &'static str {
        "the trail package is in the game"
    }

    fn declare(&self, m: &mut Module<'_>) {
        m.func(
            "cut_trail",
            "End the entity's trail where it is: what it has laid fades or stays as it would, and its next move begins another. Call it before putting an entity somewhere else at once.",
        )
        .arg("entity", Entity)
        .run(|call, (id,)| {
            call.ctx()
                .commands
                .push(ScriptCommand::Module(ModuleCommand::new("cut_trail", Ask::Cut(id))));
        });
        m.func(
            "clear_trails",
            "Remove every trail in the scene, kept ones too.",
        )
        .run(|call, ()| {
            call.ctx()
                .commands
                .push(ScriptCommand::Module(ModuleCommand::new(
                    "clear_trails",
                    Ask::Clear,
                )));
        });
        m.func(
            "set_trail_reveal",
            "Draw every trail only up to the points laid at or before game time `until` (seconds, as trail_time() counts): the fight so far, played back. A negative `until` draws everything again, as every scene starts. Trails are still laid and kept while it is on.",
        )
        .arg("until", Num)
        .run(|call, (until,)| reveal(call, until, 0.0));
        m.func(
            "set_trail_reveal",
            "Draw every trail only up to game time `until`, the last `glow` seconds before it brightened: five times at the very end, falling smoothly to no change at `until - glow`. A negative `until` draws everything again.",
        )
        .arg("until", Num)
        .arg("glow", Num)
        .run(|call, (until, glow)| reveal(call, until, glow));
        m.func(
            "trail_time",
            "The game time, in seconds, the trails were last fed at (0 before the first frame): the newest point's time, and where a set_trail_reveal that has caught up stands.",
        )
        .returns(Num, "seconds")
        .run(|call, ()| call.ctx().module_state.get_mut::<Counts>().fed_at);
        m.func(
            "trail_points",
            "How many points every trail in the scene holds together, as of the last frame.",
        )
        .returns(Int, "points")
        .run(|call, ()| call.ctx().module_state.get_mut::<Counts>().points);
    }
}
