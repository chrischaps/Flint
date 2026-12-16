//! The terrain package's player part (#1623, ADR 0138 decision 5): what a
//! launcher lists ([`PACKAGE`]).
//!
//! | when | what |
//! |---|---|
//! | the scene's bind (the kernel's scene binder, every host) | [`scene::bind_terrain`](crate::scene::bind_terrain): every `terrain`'s chunks and material built into the renderer (#1888: a range's tiles side by side), and their [`SceneGround`] handed back, a tile each (its grass the grass package's, grown on that ground, #1742) |
//! | a scene no renderer binds (`flint playtest` without `--render`, #1343) | [`scene::read_ground`](crate::scene::read_ground), the kernel's ground reader (`Registry::ground_reader`): the same [`SceneGround`] made with no GPU |
//! | the player, after the bind or the read | physics' static heightfield over each tile's grid (the physics package's, #1617) |
//! | the scene's build | the [`TerrainSubsystem`], which hands the `terrain` module (`terrain_height`, `terrain_normal`, `terrain_slope`, `terrain_surface`) the ground the host kept in its resources |
//! | each frame's `PreScripts` | a range's tiles streamed by the camera and by the points scripts hold (`terrain_hold`, #1990), where the ground is out for physics, and `terrain_ready` for each held point whose ground came in |
//! | a package's fixed step (#1819) | the same ground, `ctx.resources.get::<SceneGround>()`: [`SceneGround::at`] is height, normal and layer weights at a point in one call |
//! | a package's fixed step or a script (#1987) | the scene's tracks in the snow, [`GroundTracks`] in the run's resources and the `terrain` module's `terrain_stamp`: stamped there, drawn from the frame's sync |
//!
//! Every scene builds the subsystem, so `terrain_height` answers 0.0 in a
//! scene without a terrain, as it always did. A capture keeps its bind's
//! ground (#1731), so it reads what the player reads.

mod forest;
mod hold;
mod live;
mod module;
mod panel;
mod stream;
mod watch;

use crate::components as comp;
use crate::scene::{bind_terrains_holding, LoadedTerrain};
use flint_geometry::tracks::{TrackSettings, DEFAULT_DEPTH, DEFAULT_PAGES, DEFAULT_TEXEL};
use flint_package::bind::{BindCtx, GroundCtx, GroundTracks, SceneGround};
use flint_package::surfaces::GroundGaps;
use flint_package::{Package, Registry, SceneCtx, Stage, StageCtx, Subsystem};
use std::path::{Path, PathBuf};

pub use crate::TerrainLiveFields;
pub use hold::{HeldPoint, TerrainHolds, TERRAIN_READY};
pub use live::live_fields;
pub use module::{TerrainGround, TerrainModule, TERRAIN_MODULE};
pub use stream::{StreamCounts, Streamer, FRAME_BUDGET_MS};

pub use crate::PACKAGE_NAME;

/// The `terrain` package (`packages/terrain/package.toml`).
pub static PACKAGE: TerrainPackage = TerrainPackage;

pub struct TerrainPackage;

impl Package for TerrainPackage {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    /// Its scene binder, its subsystem (every scene has one), its line for
    /// a project that leaves it out, its script module and its render
    /// feature (#1740: every host's renderer draws the terrain through it;
    /// the command line's points copy it from here).
    fn register(&self, registry: &mut Registry) {
        registry
            .scene_binder(bind)
            .ground_reader(read_ground)
            .named_subsystem(PACKAGE_NAME, for_scene)
            .when_left_out(left_out)
            .script_modules(&[&TERRAIN_MODULE])
            .render_feature(crate::render::TerrainFeature::make)
            .render_feature(crate::render::impostor::ImpostorFeature::make);
        // Its F3 panel for a scene that streams (#1990), where the player
        // has the debug HUD
        if let Some(panels) = registry.point_mut::<flint_package::panels::ScenePanels>() {
            panels.0.push((PACKAGE_NAME, panel::for_scene));
        }
    }
}

/// The scene binder: the scene's every terrain built into the renderer the
/// scene was just bound into (#1888: a range's tiles side by side), and
/// their ground for the host.
///
/// A streamed terrain in at the bind spawns only its trees near the camera
/// (#2382): the rest are its streamer's, spawned by patch as it comes.
pub fn bind(ctx: &mut BindCtx) -> Option<SceneGround> {
    let (loaded, stand_ins, held) = bind_terrains_holding(
        ctx.gpu.renderer,
        ctx.gpu.device,
        ctx.gpu.queue,
        ctx.world,
        ctx.bound,
        ctx.focus,
        true,
    );
    if let Some(focus) = ctx.focus {
        let scale = ctx.gpu.renderer.lod_settings().draw_distance_scale;
        forest::hand_over(ctx.world, held, focus, scale);
    }
    // A streamed tile that is out answers by its stand-in (#2287)
    crate::scene::ground_with(loaded.iter().map(LoadedTerrain::ground), stand_ins)
}

/// The ground reader (#1343): the ground [`bind`] would hand back, for a
/// host with no renderer (`flint playtest` without `--render`), so its
/// player stands on the terrain and `terrain_height` answers as in a window.
pub fn read_ground(ctx: &mut GroundCtx) -> Option<SceneGround> {
    let (ground, held) = crate::scene::read_ground_holding(
        ctx.world,
        &ctx.scope.project,
        &ctx.scope.scene_dir,
        ctx.focus,
        true,
    );
    // A streamed terrain's trees near the camera (#2382), as `bind` does;
    // no renderer, so no draw distance scale, as the streamer reads it
    if let Some(focus) = ctx.focus {
        forest::hand_over(ctx.world, held, focus, 1.0);
    }
    ground
}

/// What a scene with a terrain hears when the project's `[packages]` leaves
/// `terrain` out.
fn left_out(ctx: &SceneCtx) -> Option<String> {
    let in_use = ctx.packages?;
    let uses: Vec<&str> = [comp::TERRAIN]
        .into_iter()
        .filter(|c| !ctx.world.entities_with_component(c).is_empty())
        .collect();
    flint_package::left_out_line(
        in_use,
        PACKAGE_NAME,
        &uses,
        "draw nothing and hold nothing up",
    )
}

/// Every scene has one: `terrain_height` is any scene's. In the player,
/// one whose terrain is made from its recipe watches it (#1697).
pub fn for_scene(ctx: &mut SceneCtx) -> Option<Box<dyn Subsystem>> {
    let height = TerrainGround::of(ctx.resources.get::<SceneGround>());
    ctx.script.set_module_state(height);
    // The fields other packages' parts make live (#1863: the grass's)
    let others = ctx.resources.get::<TerrainLiveFields>().cloned();
    ctx.script.set_module_state(others.unwrap_or_default());
    let scene_dir = Path::new(ctx.scene_path).parent().unwrap_or(Path::new(""));
    let live = live::LiveTerrain::all(ctx.world, ctx.project, scene_dir);
    let watches = if ctx.capture.is_none() {
        watch::SpecWatch::all(ctx)
    } else {
        Vec::new()
    };
    // The scene's tracks in the snow (#1987): one field for the run, lent
    // to packages' fixed steps and to scripts
    let tracks = GroundTracks::new(track_settings(ctx.world));
    ctx.resources.insert(tracks.clone());
    ctx.script.set_module_state(tracks.clone());
    // A range's tiles that stream by distance (#1889), and where their
    // ground is out, for physics to hold what stands there (#1975)
    let streamer = Streamer::of(ctx);
    match &streamer {
        Some(streamer) => streamer.publish_gaps(ctx.resources),
        None => {
            ctx.resources.remove::<GroundGaps>();
        }
    }
    Some(Box::new(TerrainSubsystem {
        live,
        watches,
        streamer,
        scene_dir: scene_dir.to_path_buf(),
        ready: Vec::new(),
        tracks,
        ground_tiles: Vec::new(),
    }))
}

/// How the scene keeps its tracks (#1987): its first `terrain` that writes
/// any `track_*` key says, else the defaults.
pub fn track_settings(world: &flint_ecs::FlintWorld) -> TrackSettings {
    const KEYS: [&str; 4] = ["track_texel", "track_depth", "track_pages", "track_keep"];
    let Some(view) = world
        .entities_with_component(comp::TERRAIN)
        .into_iter()
        .map(|id| world.view(*id, comp::TERRAIN))
        .find(|v| KEYS.iter().any(|k| v.has(k)))
    else {
        return TrackSettings::default();
    };
    TrackSettings {
        texel: view.f32("track_texel", DEFAULT_TEXEL),
        depth: view.f32("track_depth", DEFAULT_DEPTH),
        pages: view.i64("track_pages", DEFAULT_PAGES as i64).max(1) as usize,
        keep: view.bool("track_keep", true),
    }
    .held()
}

/// The scene's terrains, as its scripts read them (the `terrain` module)
/// and change them: what they set on a material reaches the renderer at the
/// frame's sync (#1698, [`live`]); in the player, the watch on each
/// recipe, which rebakes its terrains when it is saved (#1697, [`watch`]);
/// and in every host, a range's tiles streamed in and out by the camera's
/// distance (#1889, [`stream`]).
pub struct TerrainSubsystem {
    live: Vec<live::LiveTerrain>,
    watches: Vec<watch::SpecWatch>,
    /// The scene's streamed tiles (#1889), when it has any.
    streamer: Option<Streamer>,
    scene_dir: PathBuf,
    /// The holds whose ground came in this frame (#1990), kept for its
    /// room.
    ready: Vec<(i64, f32, f32)>,
    /// The scene's tracks in the snow (#1987), handed to the renderer at
    /// each frame's sync.
    tracks: GroundTracks,
    /// The ground's tiles at the last look: a field that keeps no tracks
    /// (`track_keep = false`) lets go of those over a tile gone.
    ground_tiles: Vec<flint_core::EntityId>,
}

impl TerrainSubsystem {
    /// A field that keeps no tracks (`track_keep = false`, #1987) lets go
    /// of every page over no tile of the ground, once a tile has gone.
    fn let_tracks_go(&mut self, resources: &flint_core::resources::Resources) {
        let keep = self.tracks.field().settings().keep;
        if keep {
            return;
        }
        let Some(ground) = resources.get::<SceneGround>() else {
            if !self.ground_tiles.is_empty() {
                self.ground_tiles.clear();
                self.tracks.field().retain_over(&[]);
            }
            return;
        };
        let tiles: Vec<_> = ground.tiles.iter().map(|t| t.entity).collect();
        if tiles == self.ground_tiles {
            return;
        }
        let gone = self.ground_tiles.iter().any(|e| !tiles.contains(e));
        self.ground_tiles = tiles;
        if gone {
            let boxes: Vec<_> = ground
                .tiles
                .iter()
                .map(|t| {
                    let min = [t.origin[0], t.origin[2]];
                    (min, [min[0] + t.size[0], min[1] + t.size[1]])
                })
                .collect();
            self.tracks.field().retain_over(&boxes);
        }
    }
}

impl Subsystem for TerrainSubsystem {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    fn script_modules(&self) -> &[&'static str] {
        &[module::MODULE]
    }

    /// Before the scripts, the recipe (#1697): a rebake lands here, before
    /// physics' frame, which takes the new ground the same frame, and the
    /// live reread takes the new recipe as its base. After every script of
    /// the frame, before it is drawn, what they changed on the terrain goes
    /// to the renderer (#1698).
    fn update(&mut self, stage: Stage, ctx: &mut StageCtx) {
        if stage == Stage::PreScripts {
            // The points scripts hold (#1990), those of an entity gone
            // let go, for the streamer to keep in beside the camera's
            let world = &*ctx.world;
            let streamer = self.streamer.as_mut();
            ctx.script.with_module_state(|holds: &mut TerrainHolds| {
                holds.forget_gone(|id| world.contains(id));
                if let Some(streamer) = streamer {
                    streamer.set_holds(holds.points());
                }
            });
            // Tiles in and out by the camera (#1889), before the scripts
            // and physics' frame, which takes their ground the same frame
            if let Some(streamer) = &mut self.streamer {
                flint_core::scope!("terrain::stream");
                streamer.frame(ctx);
            }
            for watch in &mut self.watches {
                let Some(recipe) = watch.poll(ctx, self.streamer.as_mut()) else {
                    continue;
                };
                let rebuilt: Vec<_> = watch.entities().collect();
                for live in self
                    .live
                    .iter_mut()
                    .filter(|l| rebuilt.contains(&l.entity()))
                {
                    live.rebase(ctx.world, Some(&recipe), &self.scene_dir);
                }
            }
            // Where the ground is out now, after the streaming and any
            // start over, before physics' steps (#1975)
            if let Some(streamer) = &self.streamer {
                streamer.publish_gaps(ctx.resources);
            }
            self.say_ready(ctx);
            self.let_tracks_go(ctx.resources);
            return;
        }
        if stage != Stage::Sync {
            return;
        }
        for live in &mut self.live {
            live.sync(ctx.world, ctx.renderer.as_deref_mut(), ctx.gpu);
        }
        // Every stamp of the frame, scripts' and fixed steps', to the
        // renderer (#1987)
        if let (Some(renderer), Some((device, queue))) = (ctx.renderer.as_deref_mut(), ctx.gpu) {
            if let Some(terrain) = renderer.feature_mut::<crate::render::TerrainFeature>() {
                flint_core::scope!("terrain::tracks");
                terrain.sync_tracks(device, queue, &mut self.tracks.field());
            }
        }
    }

    /// The scene's heights go with it, and its holds and tracks.
    fn scene_unloading(&mut self, ctx: &mut SceneCtx) {
        ctx.script.set_module_state(TerrainGround::default());
        ctx.script.with_module_state(TerrainHolds::clear);
        ctx.script.set_module_state(GroundTracks::default());
        ctx.resources.remove::<GroundTracks>();
        self.watches.clear();
        // A tile's work under way runs on and is dropped
        self.streamer = None;
        ctx.resources.remove::<GroundGaps>();
        ctx.resources.remove::<StreamCounts>();
    }
}

impl TerrainSubsystem {
    /// Each hold whose point's ground came in (#1990), said to the scripts
    /// as `terrain_ready` with the next frame's events; and the streamer's
    /// counts for the Terrain streaming panel. With no streamer every
    /// ground is in.
    fn say_ready(&mut self, ctx: &mut StageCtx) {
        let streamer = self.streamer.as_ref();
        let ready = &mut self.ready;
        let holds = ctx.script.with_module_state(|holds: &mut TerrainHolds| {
            holds.newly_ready(|x, z| streamer.is_none_or(|s| s.ready_at(x, z)), ready);
            holds.len()
        });
        for (handle, x, z) in self.ready.drain(..) {
            ctx.bus.push(hold::ready_event(handle, x, z));
        }
        if let Some(streamer) = &self.streamer {
            *ctx.resources.get_or_insert_with(StreamCounts::default) = streamer.counts(holds);
        }
    }
}
