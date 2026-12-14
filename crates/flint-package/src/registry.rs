//! Registration (ADR 0137 decision 4, #1552): a launcher lists its
//! packages, and each one's [`Package::register`] tells the kernel what it
//! brings, once a run, before any scene loads. The kernel then finds a
//! scene's subsystems, the game-state policy names, the script modules and
//! the debug keys here, never by a package's name.

use crate::assets::AssetMaker;
use crate::bind::{BindScene, ReadGround, SceneBinders};
use crate::{PackageFlags, Resources, SceneCtx, Subsystem};
use flint_core::package::InUse;
use flint_runtime::DebugKeyGroup;
use flint_script::ScriptModule;
use std::any::{Any, TypeId};
use std::collections::HashMap;

/// What a launcher lists: one value per package, named as its
/// `package.toml` is. A package's crate exports one as a `static`.
pub trait Package: Sync {
    /// The package's name, as its manifest's `[package] name`.
    fn name(&self) -> &'static str;

    /// Tell the kernel what this package brings. Called once a run, in the
    /// launcher's order (a package after the ones it `[requires]`).
    fn register(&self, registry: &mut Registry);
}

/// A scene subsystem's builder: its subsystem, if the scene uses it.
pub type BuildForScene = fn(&mut SceneCtx) -> Option<Box<dyn Subsystem>>;

/// A scene subsystem's builder as its package registered it (#2204): the
/// package, the name of the subsystem it builds and the builder. The name is
/// what the subsystem's [`Subsystem::name`] gives once built, so a tool can
/// name a subsystem no scene has built yet (`flint describe`) and join it to
/// a profiler scope or a debug-key group's `owner`.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct SubsystemBuilder {
    /// The package whose `register` added it.
    pub package: &'static str,
    /// The subsystem's name, from [`Registry::named_subsystem`]; `None` for
    /// one registered with [`Registry::scene_subsystem`], which gives none.
    pub name: Option<&'static str>,
    /// The builder.
    pub build: BuildForScene,
}

impl SubsystemBuilder {
    /// Whether a subsystem named `built`, which this builder just built, is
    /// the one it was registered as: of its name, or (handing the scene on,
    /// as music's builder hands a charted suite to the chart judge rhythm
    /// fills its point with) of a package `registry` registered after this
    /// one's. A builder registered with no name passes. `Err` says both
    /// names, for the player's check where it builds.
    pub fn check_built(&self, built: &str, registry: &Registry) -> Result<(), String> {
        let Some(name) = self.name else {
            return Ok(());
        };
        if built == name {
            return Ok(());
        }
        let at = |p: &str| registry.built.iter().position(|b| *b == p);
        if let (Some(ours), Some(theirs)) = (at(self.package), at(built)) {
            if theirs > ours {
                return Ok(());
            }
        }
        Err(format!(
            "the `{}` package registered a scene subsystem named `{name}`, but its builder \
             built one named `{built}`: register it with the name its `Subsystem::name` gives",
            self.package
        ))
    }
}

/// What a scene that uses a package hears when the project's `[packages]`
/// leaves the package out: one line, or `None` when the scene doesn't use
/// it. The kernel asks it in place of the package's builders.
pub type LeftOutLine = fn(&SceneCtx) -> Option<String>;

/// What a package puts in every run's [`Resources`] (its resolver, its
/// props), called for each run's core as it is made.
pub type RunResources = fn(&mut Resources);

/// A package's look at a scene as written, before its models load
/// ([`Registry::scene_read`], #1617): the world, the entities a chunk just
/// brought (`None`: the whole scene), and the run's resources, where what
/// it read waits for the package's builder or chunk hook.
pub type SceneRead = fn(&flint_ecs::FlintWorld, Option<&[flint_core::EntityId]>, &mut Resources);

/// A package's settle of a scene file its tables are in (ADR 0137 section 4,
/// #1558): check them and fill in what they name (living's `[wooze] preset`,
/// which can set `[post_process]`'s boil too), right after the file loads
/// and before anything reads it. An error refuses the load; the scene's
/// path finds a file a table names.
pub type SettleScene = fn(&mut flint_scene::SceneFile, &std::path::Path) -> flint_core::Result<()>;

/// A package's flags on the player's command line (ADR 0137 section 4,
/// #1585): its `clap::Args` group added to the kernel's command, and the
/// group read back from the matches into [`PackageFlags`].
#[derive(Clone, Copy)]
struct FlagGroup {
    augment: fn(clap::Command) -> clap::Command,
    read: fn(&'static str, &clap::ArgMatches, &mut PackageFlags) -> Result<(), clap::Error>,
}

fn read_group<A: clap::FromArgMatches + Clone + Send + Sync + 'static>(
    package: &'static str,
    matches: &clap::ArgMatches,
    flags: &mut PackageFlags,
) -> Result<(), clap::Error> {
    flags.add(package, A::from_arg_matches(matches)?);
    Ok(())
}

/// Everything the listed packages registered, in the order they did.
///
/// A builder belongs to the package whose `register` added it, so the
/// kernel can skip a package the project leaves out without the package
/// asking (ADR 0137 decision 8).
#[derive(Default)]
pub struct Registry {
    built: Vec<&'static str>,
    current: &'static str,
    builders: Vec<SubsystemBuilder>,
    left_out: Vec<(&'static str, LeftOutLine)>,
    policies: Vec<&'static str>,
    modules: Vec<(&'static str, &'static dyn ScriptModule)>,
    everywhere: Vec<(&'static str, &'static str)>,
    debug_keys: Vec<(&'static str, DebugKeyGroup)>,
    run_resources: Vec<(&'static str, RunResources)>,
    settles: Vec<(&'static str, SettleScene)>,
    makers: Vec<(&'static str, &'static dyn AssetMaker)>,
    binders: Vec<(&'static str, BindScene)>,
    growers: Vec<(&'static str, crate::bind::GrowOnGround)>,
    ground_readers: Vec<(&'static str, ReadGround)>,
    scene_reads: Vec<(&'static str, SceneRead)>,
    hud: Option<(&'static str, crate::hud::MakeHud)>,
    /// Each package's render feature's maker (ADR 0141, #1736).
    render_features: crate::render::RenderFeatures,
    /// Each style package's styles and looks (ADR 0143 decision 5, #1915).
    styles: crate::styles::PackageStyles,
    player_args: Vec<(&'static str, FlagGroup)>,
    /// Registration points, one value per Rust type (ADR 0137 section 4).
    points: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
}

/// The line a scene that uses `package` hears when the project's
/// `[packages]` leaves it out (#1528): what it uses, what that means, and
/// the line to add. `None` when the scene uses none of it. One wording for
/// the kernel and every package, as `flint check` calls each part
/// `unlisted-package`.
pub fn left_out_line(in_use: &InUse, package: &str, uses: &[&str], and_so: &str) -> Option<String> {
    (!uses.is_empty()).then(|| {
        format!(
            "[{package}] [packages] in flint.toml leaves out `{package}`: the scene's {} {and_so} \
             ({})",
            uses.join(", "),
            in_use.hint_for(package)
        )
    })
}

impl Registry {
    /// Each package registered in turn. A name listed twice registers once,
    /// the first time.
    pub fn of(packages: &[&dyn Package]) -> Self {
        let mut registry = Self::default();
        for package in packages {
            registry.add(*package);
        }
        registry
    }

    /// `package` registered after those already here; `false` when a
    /// package of its name already is.
    pub fn add(&mut self, package: &dyn Package) -> bool {
        let name = package.name();
        if self.has(name) {
            tracing::debug!("package {name} is listed twice; registered once");
            return false;
        }
        self.built.push(name);
        let before = std::mem::replace(&mut self.current, name);
        package.register(self);
        self.current = before;
        true
    }

    // ── What a package registers ──────────────────────────────────────

    /// A scene subsystem's builder, with the name of the subsystem it
    /// builds (#2204): asked at each scene's entry, after those registered
    /// before it. `name` is what the subsystem's [`Subsystem::name`] gives,
    /// so `flint describe` names it before any scene builds it; the player
    /// checks the two agree each time it builds one
    /// ([`SubsystemBuilder::check_built`]).
    pub fn named_subsystem(&mut self, name: &'static str, build: BuildForScene) -> &mut Self {
        self.builders.push(SubsystemBuilder {
            package: self.current,
            name: Some(name),
            build,
        });
        self
    }

    /// A scene subsystem's builder with no name: [`named_subsystem`]'s
    /// older form, which `flint describe` lists with no name. Prefer
    /// [`named_subsystem`].
    ///
    /// [`named_subsystem`]: Registry::named_subsystem
    pub fn scene_subsystem(&mut self, build: BuildForScene) -> &mut Self {
        self.builders.push(SubsystemBuilder {
            package: self.current,
            name: None,
            build,
        });
        self
    }

    /// The line a scene that uses this package hears when the project
    /// leaves the package out (#1528).
    pub fn when_left_out(&mut self, line: LeftOutLine) -> &mut Self {
        self.left_out.push((self.current, line));
        self
    }

    /// A name a game state's policy may pause (#727): `living: "pause"`.
    pub fn policy(&mut self, name: &'static str) -> &mut Self {
        if !self.policies.contains(&name) {
            self.policies.push(name);
        }
        self
    }

    /// Script modules, declared for every scene and enabled where a
    /// subsystem that owns them runs (#698).
    pub fn script_modules(&mut self, modules: &[&'static dyn ScriptModule]) -> &mut Self {
        for module in modules {
            self.modules.push((self.current, *module));
        }
        self
    }

    /// A group of debug keys (#717), live while a subsystem that declares
    /// them is in the scene.
    pub fn debug_keys(&mut self, group: DebugKeyGroup) -> &mut Self {
        self.debug_keys.push((self.current, group));
        self
    }

    /// What this package puts in each run's resources ([`Resources`]):
    /// called for every core the kernel makes, before any scene.
    pub fn run_resources(&mut self, put: RunResources) -> &mut Self {
        self.run_resources.push((self.current, put));
        self
    }

    /// A settle of the scene files this package has tables in: every host
    /// that loads a scene runs it ([`Registry::settle`]), the player, a
    /// transition, `flint render` and the viewer alike.
    pub fn settle_scene(&mut self, settle: SettleScene) -> &mut Self {
        self.settles.push((self.current, settle));
        self
    }

    /// A look at a scene as written, before the host loads its models
    /// (#1617): the model loader expands a model of several nodes into
    /// child entities and takes the parent's `model`, so what an entity
    /// named is read here (physics' mesh colliders, #729). Asked at a
    /// scene's entry (every entity) and a chunk's load (its entities), in
    /// the player only, never in a capture.
    pub fn scene_read(&mut self, read: SceneRead) -> &mut Self {
        self.scene_reads.push((self.current, read));
        self
    }

    /// A maker of assets by name (`crate::assets`), asked at each scene's
    /// load, for spawned entities and each frame, after those before it.
    pub fn asset_maker(&mut self, maker: &'static dyn AssetMaker) -> &mut Self {
        self.makers.push((self.current, maker));
        self
    }

    /// A package's share of a scene the renderer binds (`crate::bind`,
    /// #1623): run right after `bind_scene`, before the models, in every
    /// host that binds a scene.
    pub fn scene_binder(&mut self, bind: BindScene) -> &mut Self {
        self.binders.push((self.current, bind));
        self
    }

    /// What a package grows on the scene's ground (`crate::bind`, #1742):
    /// run after every scene binder, with the ground they made, in every
    /// host that binds a scene.
    pub fn ground_grower(&mut self, grow: crate::bind::GrowOnGround) -> &mut Self {
        self.growers.push((self.current, grow));
        self
    }

    /// A package's ground for a scene no renderer binds (`crate::bind`,
    /// #1343): what its scene binder hands back, made with no GPU. The
    /// player asks it when it has no renderer (`flint playtest` without
    /// `--render`), so the scene is stood on as it is in a window.
    pub fn ground_reader(&mut self, read: ReadGround) -> &mut Self {
        self.ground_readers.push((self.current, read));
        self
    }

    /// A render feature's maker (ADR 0141 section 1, #1736): every host
    /// that builds a renderer makes one of it, in registration order, and
    /// the renderer draws it at the places and bands it names. Registered
    /// once here; the command line's points carry the same list.
    pub fn render_feature(&mut self, make: flint_render::feature::MakeFeature) -> &mut Self {
        self.render_features.add(self.current, make);
        self
    }

    /// A style (ADR 0143 decision 5, #1915): a descriptor the kernel's
    /// style frame draws, put under every host's base style registry
    /// before a scene binds, as this package's. A style package has no
    /// render feature and no subsystem; its place in a chain is its
    /// descriptor's `default_order`.
    pub fn style(&mut self, style: &'static flint_render::stylize::StyleDescriptor) -> &mut Self {
        // Its old flat keys and shading boil, known to the run from here,
        // before any scene is read (ADR 0143 decision 4, #1955)
        flint_render::stylize::note_known(style);
        self.styles.add(self.current, style);
        self
    }

    /// A source of styles a scene keeps as files (#1929: the `user-styles`
    /// package's `.shader.toml`s): every host's base style registry holds
    /// it (`StyleRegistry::add_source`), so binding a scene, its hot reload,
    /// `flint check` and a bundle ask it rather than call it by name.
    pub fn style_source(
        &mut self,
        source: &'static dyn flint_render::stylize::StyleSource,
    ) -> &mut Self {
        self.styles.add_source(self.current, source);
        self
    }

    /// A look a style package brings (`name` and a `.look.toml`'s text):
    /// found by name, as the engine's compiled-in looks are, in every host
    /// that installs the package list's looks.
    pub fn look(&mut self, name: &'static str, text: &'static str) -> &mut Self {
        self.styles.add_look(self.current, name, text);
        self
    }

    /// The run's view composer's maker (ADR 0141 section 13, #1739): what
    /// draws the frame as several views on one page (comic panels). Every
    /// host that builds a renderer makes one into it. One a run: a second
    /// package's replaces the first's, with a warning.
    pub fn view_composer(&mut self, make: flint_render::view_composer::MakeComposer) -> &mut Self {
        self.render_features.set_composer(self.current, make);
        self
    }

    /// The run's debug HUD (#1559): what makes the F3/F4 panels, lays them
    /// out and drives the keys. One a run: a second package's replaces the
    /// first's, with a warning.
    pub fn debug_hud(&mut self, make: crate::hud::MakeHud) -> &mut Self {
        if let Some((before, _)) = self.hud {
            tracing::warn!(
                "package {} registers a debug HUD over {before}'s; the last one is used",
                self.current
            );
        }
        self.hud = Some((self.current, make));
        self
    }

    /// A registration point of this package: a value of its own type that
    /// a later package fills at its `register` ([`Registry::point_mut`]),
    /// and this package's builders read ([`Registry::point`]). Music's
    /// chart judge is one, which rhythm fills, and procgen's load steps,
    /// which living fills (ADR 0137 section 4). A second insert of a type
    /// replaces the first.
    pub fn insert_point<T: Any + Send + Sync>(&mut self, value: T) -> &mut Self {
        self.points.insert(TypeId::of::<T>(), Box::new(value));
        self
    }

    /// This package's debug view (#1770): lines over the frame under a
    /// `--debug-mode` name, in the player and `flint render`
    /// ([`crate::debug_view`]). A name a shading mode or an earlier view
    /// has is refused with a warning.
    pub fn debug_view(
        &mut self,
        name: &'static str,
        does: &'static str,
        draw: crate::debug_view::DrawView,
    ) -> &mut Self {
        use crate::debug_view::{DebugView, DebugViews};
        let package = self.current;
        let taken = flint_render::DebugMode::named(name).is_some()
            || self
                .point::<DebugViews>()
                .is_some_and(|views| views.named(name).is_some());
        if taken {
            tracing::warn!(
                "debug view '{name}' ({package}) is already a --debug-mode name; left out"
            );
            return self;
        }
        if self.point::<DebugViews>().is_none() {
            self.insert_point(DebugViews::default());
        }
        if let Some(views) = self.point_mut::<DebugViews>() {
            views.0.push(DebugView {
                package,
                name,
                does,
                draw,
            });
        }
        self
    }

    /// Every package's debug view, in registration order (#1770).
    pub fn debug_views(&self) -> Option<&crate::debug_view::DebugViews> {
        self.point::<crate::debug_view::DebugViews>()
    }

    /// A registration point an earlier package inserted, to fill; `None`
    /// when that package isn't in the run.
    pub fn point_mut<T: Any + Send + Sync>(&mut self) -> Option<&mut T> {
        self.points
            .get_mut(&TypeId::of::<T>())
            .and_then(|value| value.downcast_mut::<T>())
    }

    /// A registration point, as the packages after its owner left it.
    pub fn point<T: Any + Send + Sync>(&self) -> Option<&T> {
        self.points
            .get(&TypeId::of::<T>())
            .and_then(|value| value.downcast_ref::<T>())
    }

    /// This package's flags on `flint-player` and `flint play` (ADR 0137
    /// section 4, #1585): the group `A` joins the player's command line in
    /// a build that has the package, and its parsed value is put in each
    /// run's resources, where the package's builder reads it as `A`
    /// (`resources.get::<A>()`). Living's `--compare` and `--split`. A flag
    /// named as one of the kernel's, or another package's, is a clap
    /// panic at the first parse: `packages::tests` parses the stock list.
    pub fn player_args<A: clap::Args + Clone + Send + Sync + 'static>(&mut self) -> &mut Self {
        self.player_args.push((
            self.current,
            FlagGroup {
                augment: A::augment_args,
                read: read_group::<A>,
            },
        ));
        self
    }

    // ── What the kernel reads ─────────────────────────────────────────

    /// `command` with every package's player flags added, in registration
    /// order: what `flint-player` and `flint play` parse. The command keeps
    /// its own description: a group's doc comment never becomes it (#2140).
    pub fn augment_player_args(&self, command: clap::Command) -> clap::Command {
        self.player_args.iter().fold(command, |command, (_, args)| {
            crate::cli::flags::join(command, args.augment)
        })
    }

    /// Each package's player flags, read back from `matches` (of a
    /// command [`augment_player_args`](Registry::augment_player_args) made).
    pub fn read_player_args(
        &self,
        matches: &clap::ArgMatches,
    ) -> Result<PackageFlags, clap::Error> {
        let mut flags = PackageFlags::default();
        for (package, args) in &self.player_args {
            (args.read)(package, matches, &mut flags)?;
        }
        Ok(flags)
    }

    /// The packages whose `register` ran, in order: what this binary was
    /// built with.
    pub fn built_with(&self) -> &[&'static str] {
        &self.built
    }

    /// Whether `package` registered.
    pub fn has(&self, package: &str) -> bool {
        self.built.contains(&package)
    }

    /// Every scene subsystem's builder, with the package it belongs to.
    pub fn builders(&self) -> impl Iterator<Item = (&'static str, BuildForScene)> + '_ {
        self.builders.iter().map(|b| (b.package, b.build))
    }

    /// Every scene subsystem's builder as registered, in order: its
    /// package and the name of the subsystem it builds (#2204).
    pub fn subsystem_builders(&self) -> impl Iterator<Item = SubsystemBuilder> + '_ {
        self.builders.iter().copied()
    }

    /// The left-out lines of `package`.
    pub fn left_out_lines(&self, package: &str) -> impl Iterator<Item = LeftOutLine> + '_ {
        let package = package.to_string();
        self.left_out
            .iter()
            .filter(move |(p, _)| *p == package)
            .map(|(_, line)| *line)
    }

    /// Script modules enabled in every scene while the package is in,
    /// with no subsystem to own them (#1619): the music's `music_beat()`,
    /// which reads -1 in a scene with no music. Declared as
    /// [`script_modules`](Registry::script_modules) are.
    pub fn every_scene_modules(&mut self, modules: &[&'static dyn ScriptModule]) -> &mut Self {
        for module in modules {
            self.modules.push((self.current, *module));
            self.everywhere.push((self.current, module.name()));
        }
        self
    }

    /// The names a game state's policy may give.
    pub fn policies(&self) -> &[&'static str] {
        &self.policies
    }

    /// Every registered script module, in order.
    pub fn modules(&self) -> impl Iterator<Item = &'static dyn ScriptModule> + '_ {
        self.modules.iter().map(|(_, m)| *m)
    }

    /// The modules every scene has enabled
    /// ([`every_scene_modules`](Registry::every_scene_modules)), less those
    /// of a package `packages` leaves out.
    pub fn modules_everywhere<'a>(
        &'a self,
        packages: Option<&'a InUse>,
    ) -> impl Iterator<Item = &'static str> + 'a {
        self.everywhere
            .iter()
            .filter(move |(p, _)| packages.is_none_or(|in_use| in_use.is_on(p)))
            .map(|(_, m)| *m)
    }

    /// The debug HUD a package registered, to make once a run; `None` in a
    /// build without the debug-hud package.
    pub fn hud(&self) -> Option<crate::hud::MakeHud> {
        self.hud.map(|(_, make)| make)
    }

    /// Every registered debug-key group, in order.
    pub fn debug_key_groups(&self) -> impl Iterator<Item = DebugKeyGroup> + '_ {
        self.debug_keys.iter().map(|(_, g)| *g)
    }

    /// [`debug_key_groups`](Self::debug_key_groups), each with the package
    /// that registered it: what `flint describe` names a key's owner by
    /// (#2184).
    pub fn debug_key_groups_by_package(
        &self,
    ) -> impl Iterator<Item = (&'static str, DebugKeyGroup)> + '_ {
        self.debug_keys.iter().copied()
    }

    /// Put every package's run resources in `resources`, in order.
    pub fn make_resources(&self, resources: &mut Resources) {
        for (_, put) in &self.run_resources {
            put(resources);
        }
    }

    /// Settle `scene` (loaded from `path`) through every package's
    /// [`settle_scene`](Registry::settle_scene), in order; the first error
    /// refuses it. With none registered the file is as it loaded.
    pub fn settle(
        &self,
        scene: &mut flint_scene::SceneFile,
        path: &std::path::Path,
    ) -> flint_core::Result<()> {
        for (_, settle) in &self.settles {
            settle(scene, path)?;
        }
        Ok(())
    }

    /// Every [`scene_read`](Registry::scene_read) of the packages
    /// `packages` lets in, in the order registered.
    pub fn scene_reads_in<'a>(
        &'a self,
        packages: Option<&'a InUse>,
    ) -> impl Iterator<Item = SceneRead> + 'a {
        self.scene_reads
            .iter()
            .filter(move |(package, _)| packages.is_none_or(|in_use| in_use.is_on(package)))
            .map(|(_, read)| *read)
    }

    /// Every asset maker, in the order registered. None: every name a
    /// scene gives is a file.
    pub fn asset_makers(&self) -> impl Iterator<Item = &'static dyn AssetMaker> + '_ {
        self.makers.iter().map(|(_, m)| *m)
    }

    /// The asset makers of the packages `packages` lets in, in the order
    /// registered (#1578): a maker belongs to the package that registered
    /// it, so one the project's `[packages]` leaves out makes nothing and
    /// every name it would have made is the file loader's (ADR 0137
    /// decision 8). `None`: every package is in.
    pub fn asset_makers_in<'a>(
        &'a self,
        packages: Option<&'a InUse>,
    ) -> impl Iterator<Item = &'static dyn AssetMaker> + 'a {
        self.makers
            .iter()
            .filter(move |(package, _)| packages.is_none_or(|in_use| in_use.is_on(package)))
            .map(|(_, m)| *m)
    }

    /// Every render feature's maker, in the order registered: what each
    /// host makes its renderer's features from (ADR 0141, #1736).
    pub fn render_features(&self) -> crate::render::RenderFeatures {
        self.render_features.clone()
    }

    /// Every style and look the packages registered, in order: what each
    /// host puts under its base style registry (ADR 0143, #1915). The
    /// command line's points carry the same.
    pub fn styles(&self) -> crate::styles::PackageStyles {
        self.styles.clone()
    }

    /// Every scene binder, each with its package, in the order registered:
    /// what a host without this registry is handed (the scene viewer).
    pub fn scene_binders(&self) -> SceneBinders {
        SceneBinders(self.binders.clone(), self.growers.clone())
    }

    /// Run the scene binders of the packages `packages` lets in on `ctx`
    /// (`None`: every package is in), and hand back the ground one built.
    pub fn bind_scene(
        &self,
        packages: Option<&InUse>,
        ctx: &mut crate::bind::BindCtx,
    ) -> Option<crate::bind::SceneGround> {
        crate::bind::bind_with(
            self.binders.iter().copied(),
            self.growers.iter().copied(),
            packages,
            ctx,
        )
    }

    /// Ask the ground readers of the packages `packages` lets in (`None`:
    /// every package is in) for the scene's ground, with no renderer.
    pub fn read_ground(
        &self,
        packages: Option<&InUse>,
        ctx: &mut crate::bind::GroundCtx,
    ) -> Option<crate::bind::SceneGround> {
        crate::bind::read_with(self.ground_readers.iter().copied(), packages, ctx)
    }

    /// The packages that registered an asset maker `packages` leaves out,
    /// each once, in the order registered.
    pub fn asset_makers_left_out(&self, packages: Option<&InUse>) -> Vec<&'static str> {
        let Some(in_use) = packages else {
            return Vec::new();
        };
        let mut out: Vec<&'static str> = Vec::new();
        for (package, _) in &self.makers {
            if !in_use.is_on(package) && !out.contains(package) {
                out.push(package);
            }
        }
        out
    }
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registry")
            .field("built_with", &self.built)
            .field("builders", &self.builders.len())
            .field("asset_makers", &self.makers.len())
            .field("scene_binders", &self.binders.len())
            .field("ground_readers", &self.ground_readers.len())
            .field("policies", &self.policies)
            .field(
                "modules",
                &self.modules().map(|m| m.name()).collect::<Vec<_>>(),
            )
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Named(&'static str, fn(&mut Registry));

    impl Package for Named {
        fn name(&self) -> &'static str {
            self.0
        }
        fn register(&self, registry: &mut Registry) {
            (self.1)(registry)
        }
    }

    fn none(_: &mut SceneCtx) -> Option<Box<dyn Subsystem>> {
        None
    }

    fn no_feature(
        _: &flint_render::feature::FeatureCx,
    ) -> Box<dyn flint_render::feature::RenderFeature> {
        unreachable!("the test makes none")
    }

    fn no_pass(
        _: &flint_render::stylize::StyleDevice,
    ) -> Box<dyn flint_render::stylize::StylePass> {
        unreachable!("the test builds none")
    }

    static TOY_STYLE: flint_render::stylize::StyleDescriptor =
        flint_render::stylize::StyleDescriptor::new(
            "utest_pkg_style",
            "Toy",
            flint_render::stylize::StyleStage::Display,
            no_pass,
        )
        .default_order(6.0);

    /// A style package's style (#1915): registered as its package's, in
    /// every base a host makes from the list, and left out (and named as
    /// left out) when `[packages]` leaves its package out.
    #[test]
    fn a_style_belongs_to_its_package_and_every_base_holds_it() {
        let a = Named("toy", |r| {
            r.style(&TOY_STYLE)
                .look("utest_toy_look", "[look]\nname = \"utest_toy_look\"\n");
        });
        let registry = Registry::of(&[&a]);
        let styles = registry.styles();
        assert_eq!(styles.packages(), ["toy"]);
        let base = styles.base(None);
        assert_eq!(base.package_of("utest_pkg_style"), Some("toy"));
        assert!(base.is_game_style("utest_pkg_style"));
        assert!(
            base.find("mask_view").is_some(),
            "the kernel's styles under it"
        );

        let mut points = crate::cli::Points::new();
        points.insert(registry.styles());
        let from_points = crate::styles::PackageStyles::of_points(&points).base(None);
        assert!(from_points.find("utest_pkg_style").is_some());

        let mut out = base.clone();
        out.leave_out_packages(|p| p == "toy");
        assert!(out.find("utest_pkg_style").is_none());
        let why = out.missing("utest_pkg_style").expect("named as left out");
        assert!(why.contains("the `toy` package's style"), "{why}");
        assert!(Registry::default().styles().is_empty());
    }

    /// A render feature's maker belongs to its package, in registration
    /// order, and the command line's points carry the same list (#1736).
    #[test]
    fn render_features_are_listed_by_package_in_order() {
        let a = Named("ocean", |r| {
            r.render_feature(no_feature);
        });
        let b = Named("grass", |r| {
            r.render_feature(no_feature);
        });
        let registry = Registry::of(&[&a, &b]);
        let features = registry.render_features();
        assert_eq!(features.packages().collect::<Vec<_>>(), ["ocean", "grass"]);
        let mut points = crate::cli::Points::new();
        points.insert(features);
        crate::render::RenderFeatures::add_to(&mut points, "game", no_feature);
        let listed = points.get::<crate::render::RenderFeatures>().unwrap();
        assert_eq!(
            listed.packages().collect::<Vec<_>>(),
            ["ocean", "grass", "game"]
        );
        assert!(Registry::default().render_features().is_empty());
    }

    #[test]
    fn each_builder_belongs_to_the_package_that_registered_it() {
        let a = Named("a", |r| {
            r.scene_subsystem(none).policy("a");
        });
        let b = Named("b", |r| {
            r.scene_subsystem(none).scene_subsystem(none).policy("a");
        });
        let registry = Registry::of(&[&a, &b, &a]);
        assert_eq!(registry.built_with(), ["a", "b"]);
        let owners: Vec<&str> = registry.builders().map(|(p, _)| p).collect();
        assert_eq!(owners, ["a", "b", "b"]);
        assert_eq!(registry.policies(), ["a"], "a policy is named once");
        assert!(registry.has("b") && !registry.has("c"));
    }

    /// A builder carries the name of the subsystem it builds (#2204), and
    /// the check fails when the subsystem built has another, unless a
    /// package registered after the builder's built it (music's chart
    /// judge, rhythm's subsystem).
    #[test]
    fn a_builder_is_held_to_the_name_it_registered() {
        let music = Named("music", |r| {
            r.named_subsystem("music", none).scene_subsystem(none);
        });
        let rhythm = Named("rhythm", |_| {});
        let registry = Registry::of(&[&music, &rhythm]);
        let builders: Vec<SubsystemBuilder> = registry.subsystem_builders().collect();
        assert_eq!(
            builders
                .iter()
                .map(|b| (b.package, b.name))
                .collect::<Vec<_>>(),
            [("music", Some("music")), ("music", None)]
        );
        let named = builders[0];
        assert_eq!(named.check_built("music", &registry), Ok(()));
        assert_eq!(named.check_built("rhythm", &registry), Ok(()), "handed on");
        let why = named.check_built("musik", &registry).unwrap_err();
        assert!(
            why.contains("named `music`") && why.contains("`musik`"),
            "{why}"
        );
        // A package registered before the builder's builds nothing of it
        let early = Registry::of(&[&rhythm, &music]);
        let named = early.subsystem_builders().next().unwrap();
        assert!(named.check_built("rhythm", &early).is_err());
        assert_eq!(builders[1].check_built("anything", &registry), Ok(()));
    }

    /// A package's registration point, filled by a package after it and
    /// read back; absent when its owner isn't in the run.
    #[test]
    fn a_later_package_fills_an_earlier_ones_point() {
        #[derive(Default)]
        struct Judge(Option<&'static str>);
        let owner = Named("owner", |r| {
            r.insert_point(Judge::default());
        });
        let filler = Named("filler", |r| {
            if let Some(judge) = r.point_mut::<Judge>() {
                judge.0 = Some("filler's");
            }
        });
        let registry = Registry::of(&[&owner, &filler]);
        assert_eq!(registry.point::<Judge>().unwrap().0, Some("filler's"));
        let alone = Registry::of(&[&filler]);
        assert!(alone.point::<Judge>().is_none());
    }

    /// A maker is its package's (#1578): one the project's `[packages]`
    /// leaves out is skipped and named, and with no table every one runs.
    #[test]
    fn a_left_out_packages_asset_maker_is_skipped_and_named() {
        struct Maker(&'static str);
        impl AssetMaker for Maker {
            fn scene(&self, _: &mut crate::assets::MakeCtx) {}
            fn pending(&self, _: &crate::Resources, name: &str) -> bool {
                name == self.0
            }
        }
        static SPECS: Maker = Maker("specs");
        static PROPS: Maker = Maker("props");
        let specs = Named("specs", |r| {
            r.asset_maker(&SPECS);
        });
        let props = Named("props", |r| {
            r.asset_maker(&PROPS);
        });
        let registry = Registry::of(&[&specs, &props]);
        let which = |packages: Option<&InUse>| -> Vec<bool> {
            let resources = crate::Resources::new();
            registry
                .asset_makers_in(packages)
                .map(|m| m.pending(&resources, "specs"))
                .collect()
        };
        assert_eq!(which(None), [true, false], "no table: both, in order");
        assert!(registry.asset_makers_left_out(None).is_empty());

        let in_use = InUse {
            manifest: "flint.toml".into(),
            on: ["engine", "props"].map(String::from).into(),
            left_out: vec![flint_core::package::parse(
                "[package]\nname = \"specs\"\nversion = \"0.1.0\"\ntier = \"standard\"\n\
                 summary = \"specs\"\nengine = \"^0.1\"\n",
                "packages/specs/package.toml".as_ref(),
            )
            .unwrap()],
            off: ["specs".to_string()].into(),
        };
        assert_eq!(which(Some(&in_use)), [false], "only props' maker");
        assert_eq!(registry.asset_makers_left_out(Some(&in_use)), ["specs"]);
    }
}
