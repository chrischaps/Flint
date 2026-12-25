//! The player's subsystems (ADR 0117 decision 2, #724 step 3): optional
//! features behind one trait, so `PlayerApp` holds a list of them instead of
//! each one's fields, and a scene that doesn't use a feature runs no code for
//! it. The trait, [`Stage`] and the contexts are the Package API's
//! (`flint_package`, ADR 0137, #1550); this file keeps the ordered list
//! ([`Subsystems`]), the builders and the lending of each context.
//!
//! A subsystem hears the scene come and go (`scene_loaded`,
//! `scene_unloading`), each [`Stage`] of the frame (`update`), each fixed
//! physics step (`fixed_update`, lent a [`FixedCtx`], #1551), the scripts'
//! commands before the player's own dispatcher (`script_command`), the debug
//! keys it declares (`debug_keys`, `on_debug_key`), a click or an Escape
//! (`on_input`), the frame's renderer inputs and its encoder (`frame_inputs`,
//! `post_encode`), the HUD (`ui`) and the end of an `--exit-after` run
//! (`exit_report`). Every hook has a default that does nothing.
//!
//! **Borrowing.** A hook never sees `PlayerApp`. It gets a context that lends
//! the parts it may touch, each borrowed from its own field: the world, the
//! clock, input, the script system, the camera, the renderer. The list lives
//! in a field of its own (`GameCore::subsystems`), so the player can lend
//! those while it walks the list. Every field is a kernel type: what a
//! package owns is in the run's `Resources` (`GameCore::resources`), which
//! every context lends (the procgen resolver, the living props, the debug
//! panels).
//!
//! **Lifetimes.** A subsystem lasts for the run (the expression feed, which
//! the host hands over) or for one scene (shallow wooze). The scene ones are
//! built when a scene is entered, by the builders the run's packages
//! registered (`flint_package::Registry::scene_subsystem`, #1552: the
//! launcher's list, `crate::packages::registry`), each of which looks at
//! the scene and makes its subsystem only if the scene uses it, and they
//! are dropped when the scene unloads. Nothing of one scene's carries into
//! the next.
//!
//! **Captures.** `flint render --scripts` builds its scene's subsystems from
//! the same list (#1252): `HeadlessGame::start_subsystems` hands each builder
//! a [`SceneCtx`] whose `capture` says what the capture asked for, so a
//! package's subsystem runs in a capture as it does in the player, with
//! nothing else to edit. A builder that builds otherwise there (a grove posed at once, music
//! on the game clock) asks `ctx.capture`; a subsystem that is the window's
//! alone says so from [`Subsystem::presentation_only`], and the capture
//! drops it and names it once in its notes.
//!
//! **Order.** Subsystems run in the order they were added. They are torn down
//! the other way round, last added first, at a scene's unloading and when the
//! player drops: [`Subsystems`] drops its members in that order itself, and is
//! declared before `audio` in `PlayerApp`, so whatever one holds of the audio
//! engine goes before the engine (ADR 0017).

use flint_core::profile;
pub(crate) use flint_package::{
    EncodeCtx, ExitReport, FixedCtx, FrameCtx, Lasts, Pads, PlayerInput, ReportCtx, SceneCtx,
    Stage, StageCtx, Subsystem,
};
use flint_render::FrameInputs;
use flint_runtime::DebugKey;
use flint_runtime::GameStateMachine;
use flint_script::context::ScriptCommand;
use std::cell::{Cell, RefCell};
use web_time::Instant;

// The scene subsystems whose code is still in this crate: the kernel's
// `field`; every package's is its own crate's (music's since #1555,
// rhythm's since #1556, living's since #1558). Each file registers what it
// brings through the run's `Registry` (#1552); nothing lists the files.
#[path = "subsystems/field.rs"]
pub(crate) mod field;
#[cfg(test)]
#[path = "subsystems/toy.rs"]
pub(crate) mod toy;

/// The player's game-state machine: a state may name the built-in systems
/// and every name a package registered as its policy (`living`), whether
/// or not this scene has it, so a state registered in one scene pauses the
/// grove of the next. Any other name is `register_state`'s error (#727).
pub(crate) fn state_machine() -> GameStateMachine {
    let mut machine = GameStateMachine::new();
    for name in crate::packages::registry().policies() {
        machine.add_system(name);
    }
    machine
}

/// A winit click as the Package API carries it (ADR 0137 section 3: winit
/// is not in the API).
pub(crate) fn click_of(
    state: winit::event::ElementState,
    button: winit::event::MouseButton,
) -> PlayerInput {
    use flint_package::Button;
    use winit::event::MouseButton;
    PlayerInput::Click {
        button: match button {
            MouseButton::Left => Button::Left,
            MouseButton::Right => Button::Right,
            MouseButton::Middle => Button::Middle,
            MouseButton::Back => Button::Back,
            MouseButton::Forward => Button::Forward,
            MouseButton::Other(n) => Button::Other(n),
        },
        pressed: state == winit::event::ElementState::Pressed,
    }
}

/// Every scene subsystem `ctx`'s scene uses, built by the builders the
/// run's packages registered, in the launcher's order: the player's list
/// and a capture's alike. A package the project's `[packages]` leaves out
/// builds nothing, and a scene that would have used it hears the line the
/// package registered for that, once (#1528, ADR 0137 decision 8). A
/// package the run lacks altogether is named first
/// (`missing_features::unbuilt`). Each subsystem built is held to the name
/// its builder registered (#2204,
/// [`SubsystemBuilder::check_built`](flint_package::SubsystemBuilder::check_built)):
/// a debug build panics on one that differs, a release build says so.
pub(crate) fn build_for_scene(ctx: &mut SceneCtx) -> Vec<Box<dyn Subsystem>> {
    let registry = crate::packages::registry();
    crate::player_app::missing_features::unbuilt(ctx);
    let mut built = Vec::new();
    let mut said: Vec<&str> = Vec::new();
    let say = |package: &'static str, ctx: &SceneCtx, said: &mut Vec<&'static str>| {
        if said.contains(&package) {
            return;
        }
        said.push(package);
        for line in registry.left_out_lines(package) {
            if let Some(line) = line(ctx) {
                tracing::warn!(target: "load", "{line}");
            }
        }
    };
    for builder in registry.subsystem_builders() {
        if ctx.leaves_out(builder.package).is_some() {
            say(builder.package, ctx, &mut said);
            continue;
        }
        let Some(subsystem) = (builder.build)(ctx) else {
            continue;
        };
        if let Err(why) = builder.check_built(subsystem.name(), registry) {
            if cfg!(debug_assertions) {
                panic!("{why}");
            }
            tracing::error!(target: "load", "{why}");
        }
        built.push(subsystem);
    }
    // A package with no scene builder says its line too (#1915: a style
    // package's, which only registers a style)
    for package in registry.built_with() {
        if ctx.leaves_out(package).is_some() {
            say(package, ctx, &mut said);
        }
    }
    built
}

/// The subsystems, and the script modules they enable (or that are on in
/// every scene with no subsystem of their own), that every scene of a stock
/// build has: the animation package's (its clips and `tween`), the
/// flipbook package's (#1620), the particles package's (#1622: an effect
/// needs no emitter in the scene), the physics package's (#1617), the
/// terrain package's (`terrain_height`, #1623), the panels package's (its
/// module's edits, #1739), the sprite package's (its `sprite` and
/// `screen_ui` modules, #1665), the audio package's and the music
/// package's `music` module (#1619), the grass package's (#1864: a game
/// may grow grass from an extension's update, after the scene's
/// subsystems are built; it lends the camera only on a frame with grass),
/// the trail package's (#2345: a script may give an entity a `trail` at
/// any time), the rig package's (#2362: its `rig` module turns a joint of
/// a skeleton a script spawns too). A test of a scene's own leaves them out.
#[cfg(test)]
pub(crate) const EVERY_SCENE: (&[&str], &[&str]) = (
    &[
        "animation",
        "audio",
        "flipbook",
        "grass",
        "ocean",
        "panels",
        "particles",
        "physics",
        "rig",
        "sprite",
        "terrain",
        "trail",
    ],
    &[
        "animation",
        "tween",
        "audio",
        "music",
        "flipbook",
        "ocean",
        "panels",
        "particle",
        "physics",
        "physics_2d",
        "nav",
        "rig",
        "sprite",
        "screen_ui",
        "terrain",
        "trail",
    ],
);

/// The enabled script modules less those [`EVERY_SCENE`] enables.
#[cfg(test)]
pub(crate) fn own_modules(modules: Vec<&'static str>) -> Vec<&'static str> {
    modules
        .into_iter()
        .filter(|m| !EVERY_SCENE.1.contains(m))
        .collect()
}

/// The player's subsystems, in the order they were added, torn down in the
/// other order.
///
/// **Timing (#2259).** Each call a loop here makes to one of them is a
/// recorder scope named by it ([`Subsystem::name`]) while the recorder
/// records, nested in the stage's `subsystems` scope, so a trace says which
/// package took the time at which stage. Where script callbacks are timed
/// (`--perf`, `--perf-report`, `--hitch-log`, `--capture-on-hitch`), a
/// stock build with no recorder too, [`Self::set_timing`] times each call
/// with the clock as well, summed by subsystem and stage into the frame's
/// [`Took`] list, which the perf readout takes at each phase's end.
#[derive(Default)]
pub(crate) struct Subsystems {
    list: Vec<Box<dyn Subsystem>>,
    /// Each one's recorder site, by its place in `list`: made from its
    /// name the first time the recorder records it, then a pointer.
    sites: Vec<Cell<Option<&'static profile::Site>>>,
    /// This frame's times so far, while timing is on. A cell, so the one
    /// loop over `&self` (`frame_inputs`) times its calls too.
    timer: RefCell<Timer>,
}

/// One subsystem's time at one stage of the frame (#2259): its calls
/// there, summed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Took {
    /// Its place in the run order, which tells two subsystems of one name
    /// apart; [`EXTENSIONS`] for the game's extensions.
    pub place: u16,
    /// [`Subsystem::name`], or `extensions`
    pub name: &'static str,
    /// The stage's label (`sound`; a fixed step's `integrate`), or the
    /// hook's for a loop that isn't a stage's (`post_encode`, `ui`,
    /// `frame_inputs`, `late_models`)
    pub stage: &'static str,
    pub ms: f32,
}

/// [`Took::place`] of the game's extensions, called after the subsystems
/// at each stage: a game's Rust, told apart from the packages'.
pub(crate) const EXTENSIONS: u16 = u16::MAX;

/// A frame's time under this is counted in its stage's phase but not
/// listed as a row: most subsystems return at once from most stages, and
/// a row for each would bury the ones that work.
pub(crate) const FLOOR_MS: f32 = 0.001;

#[derive(Debug, Default)]
struct Timer {
    on: bool,
    took: Vec<Took>,
    /// Where each stage's rows begin in `took`, this frame. A stage's loop
    /// times every subsystem in place order, so its first lap pushes a row
    /// for each, one after another, and the row of `place` is the block's
    /// start plus `place`: a fixed step's second lap finds its rows there
    /// without a search over the frame's (a search a call made a frame's
    /// timing quadratic: 100 ns a call over 220 calls, #2259).
    blocks: Vec<(&'static str, usize)>,
    /// The extensions' rows, one a stage, apart from the subsystems' blocks.
    extensions: Vec<Took>,
}

impl Timer {
    fn add(&mut self, place: u16, name: &'static str, stage: &'static str, ms: f32) {
        let block = self
            .blocks
            .iter()
            .find(|(s, _)| *s == stage)
            .map(|&(_, at)| at);
        if let Some(t) = block
            .and_then(|at| self.took.get_mut(at + place as usize))
            .filter(|t| t.place == place && t.stage == stage)
        {
            t.ms += ms;
            return;
        }
        // A stage's first lap: its first place opens the block, and each
        // place after is the next row. Anything else (a list that changed
        // under the frame) is searched for.
        let next = self.took.len();
        let fresh = match block {
            None => place == 0,
            Some(at) => at + place as usize == next,
        };
        if !fresh {
            if let Some(t) = self
                .took
                .iter_mut()
                .find(|t| t.place == place && t.stage == stage)
            {
                t.ms += ms;
                return;
            }
        }
        if block.is_none() && place == 0 {
            self.blocks.push((stage, next));
        }
        self.took.push(Took {
            place,
            name,
            stage,
            ms,
        });
    }

    fn add_extensions(&mut self, stage: &'static str, ms: f32) {
        match self.extensions.iter_mut().find(|t| t.stage == stage) {
            Some(t) => t.ms += ms,
            None => self.extensions.push(Took {
                place: EXTENSIONS,
                name: "extensions",
                stage,
                ms,
            }),
        }
    }

    fn clear(&mut self) {
        self.took.clear();
        self.blocks.clear();
        self.extensions.clear();
    }
}

/// One call to one subsystem, watched: its recorder scope, open until this
/// drops, and when it began, while timing is on.
struct Watch {
    _scope: Option<profile::Scope>,
    start: Option<Instant>,
}

impl Subsystems {
    pub(crate) fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Add one; it runs after those already here and is torn down before
    /// them.
    pub(crate) fn push(&mut self, subsystem: Box<dyn Subsystem>) {
        tracing::debug!("subsystem {} added", subsystem.name());
        self.list.push(subsystem);
        self.sites.push(Cell::new(None));
    }

    /// Time each call to a subsystem, or stop (#2259). The player turns it
    /// on with script timing.
    pub(crate) fn set_timing(&mut self, on: bool) {
        let timer = self.timer.get_mut();
        timer.on = on;
        if !on {
            timer.clear();
        }
    }

    pub(crate) fn timing(&self) -> bool {
        self.timer.borrow().on
    }

    /// The times since the last take, at or over [`FLOOR_MS`], in the
    /// order first timed; `f` reads them before they are cleared. Nothing
    /// is allocated: the list keeps its room for the next frame.
    pub(crate) fn take_times(&mut self, f: impl FnOnce(&[Took])) {
        let timer = self.timer.get_mut();
        if timer.took.is_empty() && timer.extensions.is_empty() {
            return;
        }
        timer.took.append(&mut timer.extensions);
        timer.took.retain(|t| t.ms >= FLOOR_MS);
        f(&timer.took);
        timer.clear();
    }

    /// The game's extensions took `elapsed` at `stage`.
    pub(crate) fn extensions_took(&mut self, stage: &'static str, elapsed: std::time::Duration) {
        let timer = self.timer.get_mut();
        if timer.on {
            timer.add_extensions(stage, elapsed.as_secs_f32() * 1000.0);
        }
    }

    /// Watch the call about to be made to the subsystem at `place`.
    #[inline]
    fn watch(&self, place: usize) -> Watch {
        let scope = profile::recording().then(|| profile::Scope::enter(self.site(place)));
        let start = self.timer.borrow().on.then(Instant::now);
        Watch {
            _scope: scope,
            start,
        }
    }

    /// The call `watch` watched is over: its time is `stage`'s.
    #[inline]
    fn watched(&self, watch: Watch, place: usize, stage: &'static str) {
        if let Some(start) = watch.start {
            let ms = start.elapsed().as_secs_f32() * 1000.0;
            self.timer
                .borrow_mut()
                .add(place as u16, self.list[place].name(), stage, ms);
        }
        drop(watch);
    }

    /// The recorder site of the subsystem at `place`, named by it.
    fn site(&self, place: usize) -> &'static profile::Site {
        let cell = &self.sites[place];
        match cell.get() {
            Some(site) => site,
            None => {
                let site = profile::site_named(self.list[place].name());
                cell.set(Some(site));
                site
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn names(&self) -> Vec<&'static str> {
        self.list.iter().map(|s| s.name()).collect()
    }

    /// [`Self::names`] less the subsystems every scene of a stock build has
    /// (the standard packages', [`EVERY_SCENE`]): what a test of a scene's
    /// own subsystems compares.
    #[cfg(test)]
    pub(crate) fn own_names(&self) -> Vec<&'static str> {
        self.names()
            .into_iter()
            .filter(|n| !EVERY_SCENE.0.contains(n))
            .collect()
    }

    /// Drop the scene's subsystems, last added first, keeping the run's.
    pub(crate) fn drop_scene_ones(&mut self) {
        let mut i = self.list.len();
        while i > 0 {
            i -= 1;
            if self.list[i].lasts() == Lasts::Scene {
                let gone = self.list.remove(i);
                self.sites.remove(i);
                tracing::debug!("subsystem {} dropped with its scene", gone.name());
            }
        }
    }

    /// The subsystem of type `T`, if there is one (the native hosts': the
    /// world dump, the expression feed's socket).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn find<T: Subsystem>(&self) -> Option<&T> {
        flint_package::find(&self.list)
    }

    /// The subsystem of type `T`, if there is one, to change.
    #[cfg_attr(not(test), allow(dead_code))] // the living tests' (#754)
    pub(crate) fn find_mut<T: Subsystem>(&mut self) -> Option<&mut T> {
        flint_package::find_mut(&mut self.list)
    }

    /// Every one, in run order: a capture's, for a package's CLI side to
    /// find its own in (`flint_package::CaptureGame`, #1558).
    pub(crate) fn as_slice(&self) -> &[Box<dyn Subsystem>] {
        &self.list
    }

    pub(crate) fn as_mut_slice(&mut self) -> &mut [Box<dyn Subsystem>] {
        &mut self.list
    }

    pub(crate) fn scene_loaded(&mut self, ctx: &mut SceneCtx) {
        for s in &mut self.list {
            s.scene_loaded(ctx);
        }
    }

    /// Last added first, as a teardown goes.
    pub(crate) fn scene_unloading(&mut self, ctx: &mut SceneCtx) {
        for s in self.list.iter_mut().rev() {
            s.scene_unloading(ctx);
        }
    }

    pub(crate) fn update(&mut self, stage: Stage, ctx: &mut StageCtx) {
        for place in 0..self.list.len() {
            let watch = self.watch(place);
            self.list[place].update(stage, ctx);
            self.watched(watch, place, stage.label());
        }
    }

    /// The late models loaded (#1107): what the loader made of them.
    pub(crate) fn late_models(
        &mut self,
        world: &mut flint_ecs::FlintWorld,
        models: &flint_render::model_loader::ModelLoadResult,
    ) {
        flint_core::scope!("subsystems", "late_models");
        for place in 0..self.list.len() {
            let watch = self.watch(place);
            self.list[place].late_models(world, models);
            self.watched(watch, place, "late_models");
        }
    }

    /// One stage of a fixed step, in the order they were added (#1551,
    /// #1617): the step runs each of `StepStage::ALL` over every one.
    pub(crate) fn step(&mut self, stage: flint_package::StepStage, ctx: &mut FixedCtx) {
        for place in 0..self.list.len() {
            let watch = self.watch(place);
            self.list[place].step(stage, ctx);
            self.watched(watch, place, stage.label());
        }
    }

    /// A chunk's entities are in and their models loaded (#1617).
    pub(crate) fn chunk_loaded(&mut self, spawned: &[flint_core::EntityId], ctx: &mut SceneCtx) {
        for s in &mut self.list {
            s.chunk_loaded(spawned, ctx);
        }
    }

    /// A chunk's entities are about to go.
    pub(crate) fn chunk_unloading(&mut self, ids: &[flint_core::EntityId], ctx: &mut SceneCtx) {
        for s in self.list.iter_mut().rev() {
            s.chunk_unloading(ids, ctx);
        }
    }

    /// Every module the subsystems here enable (#698).
    pub(crate) fn script_modules(&self) -> Vec<&'static str> {
        let mut modules: Vec<&'static str> = Vec::new();
        for s in &self.list {
            for m in s.script_modules() {
                if !modules.contains(m) {
                    modules.push(m);
                }
            }
        }
        modules
    }

    /// Whether a subsystem took `command`.
    pub(crate) fn script_command(&mut self, command: &ScriptCommand, ctx: &mut StageCtx) -> bool {
        self.list.iter_mut().any(|s| s.script_command(command, ctx))
    }

    /// Whether one of them declares the debug action `action`.
    pub(crate) fn declares(&self, action: &str) -> bool {
        self.list
            .iter()
            .any(|s| s.debug_keys().iter().any(|k| k.action == action))
    }

    /// Each one's name and debug keys, in run order.
    pub(crate) fn debug_keys(
        &self,
    ) -> impl Iterator<Item = (&'static str, &'static [DebugKey])> + '_ {
        self.list.iter().map(|s| (s.name(), s.debug_keys()))
    }

    /// Hand `action` to the first that declares it.
    pub(crate) fn on_debug_key(&mut self, action: &str, key: &str, ctx: &mut StageCtx) {
        if let Some(s) = self
            .list
            .iter_mut()
            .find(|s| s.debug_keys().iter().any(|k| k.action == action))
        {
            s.on_debug_key(action, key, ctx);
        }
    }

    pub(crate) fn on_input(&mut self, input: PlayerInput, ctx: &mut StageCtx) -> bool {
        self.list.iter_mut().any(|s| s.on_input(input, ctx))
    }

    pub(crate) fn post_encode(&mut self, ctx: &mut EncodeCtx) {
        flint_core::scope!("subsystems", "post_encode");
        for place in 0..self.list.len() {
            let watch = self.watch(place);
            self.list[place].post_encode(ctx);
            self.watched(watch, place, "post_encode");
        }
    }

    pub(crate) fn ui(&mut self, ui: &mut egui::Ui) {
        flint_core::scope!("subsystems", "ui");
        for place in 0..self.list.len() {
            let watch = self.watch(place);
            self.list[place].ui(ui);
            self.watched(watch, place, "ui");
        }
    }

    pub(crate) fn frame_inputs<'s>(&'s self, ctx: &FrameCtx, inputs: &mut FrameInputs<'s>) {
        flint_core::scope!("subsystems", "frame_inputs");
        for (place, s) in self.list.iter().enumerate() {
            let watch = self.watch(place);
            s.frame_inputs(ctx, inputs);
            self.watched(watch, place, "frame_inputs");
        }
    }

    /// Each subsystem's exit lines under its name, in the order they run;
    /// one that says nothing is left out (#2385).
    pub(crate) fn exit_reports(&self, ctx: &ReportCtx) -> Vec<(&'static str, Vec<String>)> {
        self.list
            .iter()
            .filter_map(|s| {
                let mut report = ExitReport::default();
                s.exit_report(ctx, &mut report);
                (!report.lines.is_empty()).then(|| (s.name(), report.lines))
            })
            .collect()
    }
}

impl Drop for Subsystems {
    /// Last added first, the order `scene_unloading` runs in.
    fn drop(&mut self) {
        while let Some(last) = self.list.pop() {
            drop(last);
        }
    }
}

/// `$body` with `$ctx` a [`StageCtx`] over `$app`'s fields, borrowed one
/// by one, so the subsystem list (another field) can be walked while it is
/// lent. The sound is the run's resource (#1619), lent with the rest.
macro_rules! with_stage_ctx {
    ($app:expr, $policy:expr, |$ctx:ident| $body:expr) => {{
        // Asked of the whole app before its fields are lent one by one
        let pixels_per_point = $crate::player_app::frame::hud_scale(
            $app.window.is_some(),
            $app.pinned_pixels_per_point(),
            $app.hud.egui_ctx.pixels_per_point(),
        );
        let offscreen: Option<&'static flint_render::HeadlessContext> = $app.offscreen;
        #[allow(unused_mut)]
        let mut $ctx = $crate::player_app::subsystem::StageCtx {
            world: &mut $app.core.world,
            clock: &$app.core.clock,
            input: &mut $app.input,
            script: &mut $app.core.script,
            camera: &$app.camera,
            policy: $policy,
            renderer: $app.scene_renderer.as_mut(),
            // The window's, else a rendered playtest's (#2288)
            gpu: $app
                .render_context
                .as_ref()
                .map(|c| (&c.device, &c.queue))
                .or(offscreen.map(|g| (&g.device, &g.queue))),
            project: &$app.core.project,
            scene_path: &$app.core.scene_path,
            scene_file_writable: $app.launch.scene_file_writable,
            pixels_per_point,
            cursor_captured: $app.focus.cursor_captured,
            note: &mut $app.hud.key_note,
            requests: &mut $app.core.script_requests,
            pads: Some($crate::player_app::subsystem::Pads::new(
                &mut $app.gilrs,
                &mut $app.pad_rumble,
                &mut $app.pads_lent,
            )),
            quit: Some(&mut $app.outcome.exit_requested),
            resources: &mut $app.core.resources,
            events: &[],
            bus: &mut $app.core.events,
        };
        $body
    }};
}
#[allow(unused_imports)]
pub(crate) use with_stage_ctx;

/// `$body` with `$ctx` a [`SceneCtx`] over `$app`'s fields. Its GPU is the
/// window's, else a rendered playtest's offscreen target (#1191), whose
/// renderer the builders are lent too: what they upload at the scene's
/// entry (a flipbook's sheets, #1657) is then drawn there as in a window.
macro_rules! with_scene_ctx {
    ($app:expr, |$ctx:ident| $body:expr) => {{
        let offscreen: Option<&'static flint_render::HeadlessContext> = $app.offscreen;
        #[allow(unused_mut)]
        let mut $ctx = $crate::player_app::subsystem::SceneCtx {
            world: &mut $app.core.world,
            scene_path: &$app.core.scene_path,
            tables: &$app.scene.tables,
            project: &$app.core.project,
            styles: &$app.core.styles,
            post: $app.scene.post_process.as_ref(),
            script: &mut $app.core.script,
            renderer: $app.scene_renderer.as_mut(),
            gpu: $app
                .render_context
                .as_ref()
                .map(|c| (&c.device, &c.queue))
                .or(offscreen.map(|g| (&g.device, &g.queue))),
            pads: Some($crate::player_app::subsystem::Pads::new(
                &mut $app.gilrs,
                &mut $app.pad_rumble,
                &mut $app.pads_lent,
            )),
            capture: None,
            packages: $app.core.packages.as_ref(),
            model_config: None,
            models: None,
            resources: &mut $app.core.resources,
            preload_audio: $app.scene.preload_audio,
            registry: $crate::packages::registry(),
        };
        $body
    }};
}

/// What the player does with its subsystems: building the list for a
/// scene, and lending each hook its context.
impl super::PlayerApp {
    /// The subsystems a scene being entered has: those the run brought (the
    /// expression feed, at `Start`) and this scene's own, each only if the
    /// scene uses it, with the script modules they own enabled (#698).
    /// Called before the scene's scripts load, so their `on_init` can call
    /// those modules, as a capture's can (`HeadlessGame::start_scripts`);
    /// they hear `scene_loaded` once the scripts are up.
    pub(super) fn subsystems_build(&mut self, entry: super::scene_entry::SceneEntry) {
        if entry == super::scene_entry::SceneEntry::Start {
            // The feed belongs to the run (#518), so it outlives every scene
            if let Some(feed) = self.launch.expression_feed.take() {
                self.core.subsystems.push(Box::new(
                    super::expression_feed::ExpressionSubsystem::new(feed),
                ));
            }
            // The live world's socket and its file (#713), the run's too
            #[cfg(not(target_arch = "wasm32"))]
            {
                if let Some(listener) = self.launch.inspect.take() {
                    self.core
                        .subsystems
                        .push(Box::new(super::inspect::InspectSubsystem::new(listener)));
                }
                if let Some(dump) = self.launch.world_dump.take() {
                    self.core.subsystems.push(Box::new(dump));
                }
            }
        }
        // Where the scene's models were found, for a package that reads a
        // model's file itself (physics' mesh colliders, #1617), and the
        // models as the loader made them (skeletons, clips), kept from the
        // renderer's share of the entry for the builders (#1620)
        let config = self.scene_model_config();
        let models = self.scene_models.take();
        let built = with_scene_ctx!(self, |ctx| {
            ctx.model_config = Some(&config);
            ctx.models = models.as_ref();
            build_for_scene(&mut ctx)
        });
        for subsystem in built {
            self.core.subsystems.push(subsystem);
        }
        self.core.enable_script_modules();
        // Who the scene is played as, as a controller's builder said it
        // (ADR 0138, #1614): the scripts' `on_init` interactables
        self.core.script.set_player(self.core.player_view().player);
    }

    /// A chunk's entities are in the world and their models loaded: each
    /// subsystem takes them in (physics makes their bodies, #1617).
    pub(super) fn subsystems_chunk_loaded(&mut self, spawned: &[flint_core::EntityId]) {
        if self.core.subsystems.is_empty() {
            return;
        }
        let config = self.scene_model_config();
        with_scene_ctx!(self, |ctx| {
            ctx.model_config = Some(&config);
            self.core.subsystems.chunk_loaded(spawned, &mut ctx)
        });
    }

    /// A chunk's entities are about to be despawned.
    pub(super) fn subsystems_chunk_unloading(&mut self, ids: &[flint_core::EntityId]) {
        if self.core.subsystems.is_empty() {
            return;
        }
        with_scene_ctx!(self, |ctx| self
            .core
            .subsystems
            .chunk_unloading(ids, &mut ctx));
    }

    /// What the kernel's packages see before a scene's (or chunk's) models
    /// load (`Registry::scene_read`, #1617): a model of several nodes is
    /// expanded and its parent loses its `model` after.
    pub(super) fn read_scene_for_packages(&mut self, ids: Option<&[flint_core::EntityId]>) {
        let packages = self.core.packages.as_ref();
        for read in crate::packages::registry().scene_reads_in(packages) {
            read(&self.core.world, ids, &mut self.core.resources);
        }
    }

    /// The model loader's search for the current scene, with what it asks
    /// first (the catalog, the asset makers).
    fn scene_model_config(&mut self) -> flint_render::model_loader::ModelLoadConfig {
        let mut config = super::scene_loading::build_model_load_config(
            &self.core.project,
            &self.core.scene_path,
            &self.core.world,
            self.assets.of(&self.core.project),
        );
        super::scene_loading::say_makers_asked(&mut config, !self.core.asset_makers().is_empty());
        config
    }

    /// The scene is up: each subsystem hears `scene_loaded`, then each of
    /// the game's extensions (#754). Called last in `enter_scene`, once the
    /// scene's systems and scripts are up.
    pub(super) fn subsystems_enter_scene(&mut self) {
        if !self.core.subsystems.is_empty() {
            with_scene_ctx!(self, |ctx| self.core.subsystems.scene_loaded(&mut ctx));
        }
        self.each_extension(|ext, ctx| {
            ext.scene_loaded(ctx);
            false
        });
    }

    /// The scene is going: the game's extensions hear `scene_unloading`
    /// (#754), then each subsystem, last added first, before anything is
    /// cleared, and the scene's own go.
    pub(super) fn subsystems_leave_scene(&mut self) {
        self.each_extension(|ext, ctx| {
            ext.scene_unloading(ctx);
            false
        });
        if !self.core.subsystems.is_empty() {
            with_scene_ctx!(self, |ctx| self.core.subsystems.scene_unloading(&mut ctx));
            self.core.subsystems.drop_scene_ones();
            self.core.enable_script_modules();
        }
    }

    /// Hand a subsystem the debug action its key was pressed for.
    pub(super) fn subsystems_debug_key(&mut self, action: &str, key: &str) {
        if self.core.subsystems.is_empty() {
            return;
        }
        with_stage_ctx!(self, None, |ctx| {
            self.core.subsystems.on_debug_key(action, key, &mut ctx)
        });
    }

    /// Whether a subsystem took a click or an Escape.
    pub(super) fn subsystems_take_input(&mut self, input: PlayerInput) -> bool {
        if self.core.subsystems.is_empty() {
            return false;
        }
        with_stage_ctx!(self, None, |ctx| {
            self.core.subsystems.on_input(input, &mut ctx)
        })
    }

    /// The subsystems' lines for the `--exit-after` report.
    pub(super) fn subsystem_report(&self) -> Vec<String> {
        self.subsystem_reports(false)
            .into_iter()
            .flat_map(|(_, lines)| lines)
            .collect()
    }

    /// Each subsystem's exit lines under its name (#2385): the player's
    /// report, and a playtest's, `repeatable` unless it was asked for
    /// wall-clock times.
    pub(super) fn subsystem_reports(&self, repeatable: bool) -> Vec<(&'static str, Vec<String>)> {
        let ctx = ReportCtx {
            renderer: self.scene_renderer.as_ref(),
            resources: &self.core.resources,
            repeatable,
        };
        self.core.subsystems.exit_reports(&ctx)
    }
}

#[cfg(test)]
mod timing_cost {
    use super::*;

    /// A subsystem with nothing to do at any stage, as most are at most.
    struct Quiet;

    impl Subsystem for Quiet {
        fn name(&self) -> &'static str {
            "quiet"
        }
    }

    /// A fixed step's second lap of a stage adds to the first lap's rows,
    /// found by the block; the extensions' rows come after, one a stage.
    #[test]
    fn a_stages_second_lap_adds_to_its_rows() {
        let mut timer = Timer::default();
        for lap in 0..3 {
            for stage in ["control", "integrate"] {
                for place in 0..3u16 {
                    timer.add(place, "s", stage, 1.0 + lap as f32);
                }
            }
            timer.add_extensions("integrate", 0.5);
        }
        // A place the block doesn't cover (a list that grew mid-frame)
        timer.add(3, "late", "control", 2.0);
        timer.add(3, "late", "control", 2.0);
        let mut subsystems = Subsystems::default();
        *subsystems.timer.get_mut() = timer;
        let mut rows = Vec::new();
        subsystems.take_times(|took| {
            rows = took
                .iter()
                .map(|t| (t.place, t.stage, t.ms))
                .collect::<Vec<_>>()
        });
        assert_eq!(
            rows,
            vec![
                (0, "control", 6.0),
                (1, "control", 6.0),
                (2, "control", 6.0),
                (0, "integrate", 6.0),
                (1, "integrate", 6.0),
                (2, "integrate", 6.0),
                (3, "control", 4.0),
                (EXTENSIONS, "integrate", 1.5),
            ]
        );
        assert!(subsystems.timer.get_mut().took.is_empty());
        assert!(subsystems.timer.get_mut().blocks.is_empty());
    }

    /// What watching costs a frame (#2259): FlintKart's 11 subsystems at
    /// 20 stages and hooks, 220 calls, with timing off and on, then
    /// `take_times` handing the rows on. Run it at opt-level 3:
    /// `cargo test --config 'profile.dev.package.flint-player.opt-level=3'
    /// -p flint-player --lib watch_cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn watch_cost() {
        const STAGES: [&str; 20] = [
            "clock",
            "input",
            "pre_scripts",
            "scripts",
            "control",
            "sync_in",
            "forces",
            "integrate",
            "physics",
            "script_ui",
            "tweens",
            "late_models",
            "sound",
            "animation",
            "pose",
            "made_assets",
            "sync",
            "frame_inputs",
            "post_encode",
            "ui",
        ];
        let mut subsystems = Subsystems::default();
        for _ in 0..11 {
            subsystems.push(Box::new(Quiet));
        }
        let mut rows = 0usize;
        let mut frame = |subsystems: &mut Subsystems| {
            for stage in STAGES {
                for place in 0..subsystems.list.len() {
                    let watch = subsystems.watch(place);
                    std::hint::black_box(&subsystems.list[place]);
                    subsystems.watched(watch, place, stage);
                }
            }
            subsystems.take_times(|took| rows += took.len());
        };
        let frames = 20_000;
        for on in [false, true] {
            subsystems.set_timing(on);
            for _ in 0..1000 {
                frame(&mut subsystems);
            }
            let began = Instant::now();
            for _ in 0..frames {
                frame(&mut subsystems);
            }
            let us = began.elapsed().as_secs_f64() * 1e6 / frames as f64;
            println!(
                "timing {}: {us:.2} us a frame of 220 calls ({:.1} ns a call)",
                if on { "on" } else { "off" },
                us * 1000.0 / 220.0
            );
        }
        println!("rows handed on: {rows}");
        // What a call's two clock reads are alone, for scale
        let reads = 1_000_000;
        let began = Instant::now();
        for _ in 0..reads {
            std::hint::black_box(Instant::now());
        }
        let ns = began.elapsed().as_secs_f64() * 1e9 / reads as f64;
        println!("one Instant::now: {ns:.1} ns");
    }
}
