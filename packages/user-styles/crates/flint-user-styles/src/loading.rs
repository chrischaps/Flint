//! Loading `styles/*.shader.toml` into a [`StyleRegistry`], hot reload and
//! errors (moved from `custom.rs`, #742; the package's since #1929, where
//! the registry's own methods ask it through [`SOURCE`](crate::SOURCE)).

use super::*;

// ---------------------------------------------------------------------------
// Loading: styles/*.shader.toml
// ---------------------------------------------------------------------------

/// What a user style was loaded as: its descriptor, its description and
/// its errors, shared by the registries that hold it and the pass built
/// from it, and freed with the last of them (#742).
pub struct Loaded {
    /// The descriptor the registry hands out ([`Style`]): its names and
    /// labels interned ([`intern`]), its parameter and option lists its own.
    pub(crate) descriptor: StyleDescriptor,
    pub(crate) source: StyleSource,
    /// Bind cache keys, pass labels and target names.
    pub(super) names: BindNames,
    /// The last error (load, check or build), for hosts to show.
    pub(super) error: Mutex<Option<String>>,
    /// The images' error (#413): a file missing or that doesn't decode.
    /// Kept apart from the shader's, which a good build clears.
    pub(super) image_error: Mutex<Option<String>>,
    /// The `.shader.toml`'s modified time when last read
    /// ([`StyleRegistry::reload_changed_for`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) toml_modified: Mutex<Option<std::time::SystemTime>>,
    /// Each image option that found its choices in a folder, with what the
    /// reload poll last listed there (#558): another listing is a new
    /// install with the new choices.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) folders: Mutex<Vec<(String, Vec<String>)>>,
}

/// A style's bind cache keys, pass labels and target names. The same
/// names for every install of a style, interned: an install is told from
/// another by its generation, which [`StyleFrame`] files each group under
/// (#742).
#[derive(Clone)]
pub(super) struct BindNames {
    pub(super) input: &'static str,
    pub(super) extra: &'static str,
    pub(super) passes: Vec<PassNames>,
    /// Each target's texture names (#412): two for history (ping-ponged),
    /// else the same one twice.
    pub(super) targets: Vec<[&'static str; 2]>,
}

#[derive(Clone, Copy)]
pub(super) struct PassNames {
    pub(super) frame: &'static str,
    /// Group 3 of a pass that reads targets: the images, then its targets.
    pub(super) targets: &'static str,
    /// The render pass label (`--gpu-time` reads the style's own).
    pub(super) pass: &'static str,
}

/// One message from the passes' errors, or `None` when every pass builds.
pub(super) fn join_errors(errors: &[Option<String>]) -> Option<String> {
    let all: Vec<&str> = errors.iter().flatten().map(String::as_str).collect();
    (!all.is_empty()).then(|| all.join("\n"))
}

pub use flint_render::stylize::style_dirs;

/// A `.shader.toml` that didn't load (#425): it registered nothing, so no
/// [`Loaded`] holds its error.
#[derive(Clone)]
pub(crate) struct Failure {
    /// The style its file names (`x` for `x.shader.toml`).
    pub(super) name: String,
    pub(super) message: String,
    /// The file's modified time when it was read: the reload poll tries it
    /// again only once that moves, so a broken file reports once.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) modified: Option<std::time::SystemTime>,
}

/// What the package keeps in a registry beside its styles (#1929: the
/// registry's `failed` and `poll_dirs` until then), cloned with it.
#[derive(Clone, Default)]
pub(crate) struct UserState {
    /// The `.shader.toml`s that didn't load, by path (#425), until they do
    /// or are deleted.
    pub(crate) failed: BTreeMap<PathBuf, Failure>,
    /// The style folders the reload poll last searched, and for which
    /// scope (#1121): worked out once a scope, since working them out asks
    /// the working directory and the disk (`Project::search_dirs`).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) poll_dirs: Option<(AssetScope, Vec<PathBuf>)>,
}

impl flint_render::stylize::OwnedStyle for Loaded {
    fn descriptor(&self) -> &StyleDescriptor {
        &self.descriptor
    }

    fn into_any(self: Arc<Self>) -> Arc<dyn std::any::Any + Send + Sync> {
        self
    }

    /// Each pass's WGSL and the targets the passes write (#412), for F4's
    /// hover on the style's `user` tag.
    fn describe(&self) -> String {
        let source = &self.source;
        let mut hover = source.toml_path.display().to_string();
        for pass in &source.passes {
            hover.push('\n');
            hover.push_str(&pass.wgsl_path.display().to_string());
            if source.passes.len() > 1 {
                hover.push_str(&format!("  (pass {})", pass.name));
            }
        }
        for t in &source.targets {
            hover.push_str(&format!(
                "\ntarget {}: {} at {} of the stage{}",
                t.name,
                t.format.name(),
                t.scale,
                if t.history { ", with history" } else { "" }
            ));
        }
        hover.push_str("\nSaving any of these files reloads it");
        hover
    }
}

/// What was loaded for `style`, when the package loaded it.
pub fn loaded(style: &Style) -> Option<Arc<Loaded>> {
    style
        .owned_style()
        .and_then(|o| o.clone().into_any().downcast::<Loaded>().ok())
}

/// The user styles' half of a [`StyleRegistry`] (#274, #742): loading a
/// scene's `.shader.toml`s, their hot reload and their errors, as free
/// functions the registry's methods reach through [`SOURCE`](crate::SOURCE)
/// (#1929).
pub(crate) struct Registry;

impl Registry {
    /// The user styles `scope` can see, into `next` (which holds `from`'s
    /// native styles): what a host draws a scene with
    /// (`StyleRegistry::for_scene`). A style `from` already loaded from the
    /// same file, unchanged since, is shared rather than read again, so a
    /// transition between two scenes of one folder keeps its built passes;
    /// one only another scene could see is not in the result, so it is
    /// neither drawn nor named there (#426).
    pub(crate) fn for_scene(
        from: &StyleRegistry,
        next: &mut StyleRegistry,
        scope: &AssetScope,
        messages: &mut Vec<String>,
    ) {
        for listed in scope.list(AssetKind::Styles) {
            if let Some(kept) = Self::unchanged_from(from, &listed.path) {
                if next.find(kept.source.name.as_str()).is_none() {
                    next.install_owned(kept, false);
                }
                continue;
            }
            if let Err(e) = Self::load_file(next, &listed.path, messages) {
                messages.push(e);
            }
        }
    }

    /// The user style loaded from `path` whose file hasn't moved since.
    pub(crate) fn unchanged_from(reg: &StyleRegistry, path: &Path) -> Option<Arc<Loaded>> {
        let loaded = Self::loaded_from(reg, path)?;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let then = *loaded
                .toml_modified
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if modified(path) != then {
                return None;
            }
        }
        Some(loaded)
    }

    /// Register the style `path` describes (`StyleRegistry::load_for`):
    /// new, or in place of the style of its name loaded from another file.
    ///
    /// Which of two styles of one name wins (#426): the nearest to the
    /// scene, as for every asset. In one `styles/` folder a style is its
    /// file's name, so there is one of a name. A style this registry holds
    /// from another file (loaded for another scope) is replaced in place,
    /// as a hot reload does.
    ///
    /// A file that doesn't read (a TOML typo, a `name` that isn't the
    /// file's, an unknown input, a default outside its range, the name of a
    /// game's style) registers nothing: its error is kept by path for
    /// [`errors`](StyleRegistry::errors) until the file loads or goes
    /// (#425), so the host's card shows it as it shows a shader that fails.
    pub(crate) fn load_file(
        reg: &mut StyleRegistry,
        path: &Path,
        messages: &mut Vec<String>,
    ) -> Result<(), String> {
        // Loaded from this very file: a changed one is the reload's to read
        if Self::loaded_from(reg, path).is_some() {
            return Ok(());
        }
        // Stamped before the read, so a save during it is read at the next poll
        #[cfg(not(target_arch = "wasm32"))]
        let stamp = modified(path);
        let read = read_source(path).and_then(|source| {
            if reg.is_game_style(&source.name) {
                Err(format!(
                    "{}: \"{}\" is a style the game registers in Rust (#419); pick another name",
                    shown(path),
                    source.name
                ))
            } else {
                Ok(source)
            }
        });
        let source = match read {
            Ok(source) => source,
            Err(e) => {
                let failure = Failure {
                    name: AssetKind::Styles
                        .info()
                        .name_of(path)
                        .unwrap_or_else(|| shown(path)),
                    message: e.clone(),
                    #[cfg(not(target_arch = "wasm32"))]
                    modified: stamp,
                };
                reg.source_state_mut::<UserState>()
                    .failed
                    .insert(path.to_path_buf(), failure);
                return Err(e);
            }
        };
        reg.source_state_mut::<UserState>().failed.remove(path);
        match Self::user(reg, &source.name) {
            Some(existing) => {
                tracing::info!(
                    "style '{}': {} takes over from {} (the nearest styles/ to the scene wins)",
                    source.name,
                    shown(path),
                    shown(&existing.source.toml_path)
                );
                Self::install(reg, source, messages, true);
            }
            None => Self::install(reg, source, messages, false),
        }
        Ok(())
    }

    /// What was loaded for user style `name`.
    pub(crate) fn user(reg: &StyleRegistry, name: &str) -> Option<Arc<Loaded>> {
        reg.style(name).and_then(loaded)
    }

    /// Every user style the registry holds, in load order.
    pub(crate) fn users(reg: &StyleRegistry) -> impl Iterator<Item = Arc<Loaded>> + '_ {
        reg.styles().iter().filter_map(loaded)
    }

    /// The loaded style whose description is the file at `path`.
    pub(crate) fn loaded_from(reg: &StyleRegistry, path: &Path) -> Option<Arc<Loaded>> {
        // The spelling first: the reload poll asks this of every file in
        // every style folder, a few times a second on the frame thread, and
        // lists them from the folders the load read them from, so a loaded
        // file is spelled the same. `same_path` on a mismatch asks the
        // working directory and the disk (`anchor`): with the frame's other
        // threads busy on files that took 16-37 ms a style and stopped the
        // looks tour 150-200 ms a poll (#1121)
        Self::users(reg)
            .find(|l| l.source.toml_path == path)
            .or_else(|| {
                Self::users(reg).find(|l| flint_core::project::same_path(&l.source.toml_path, path))
            })
    }

    /// Make `source`'s descriptor and register it: appended, or with
    /// `replace`, put where the style of the same name stands (#275).
    pub(crate) fn install(
        reg: &mut StyleRegistry,
        source: StyleSource,
        messages: &mut Vec<String>,
        replace: bool,
    ) {
        let loaded = Arc::new(build_loaded(source, messages));
        reg.install_owned(loaded, replace);
    }

    /// Hot reload of the descriptions (#275), natively: read again every
    /// loaded `.shader.toml` whose modified time moved, and load any new
    /// one in the style folders `scope` searches ([`style_dirs`]), by the
    /// same rule a load follows: a file that appears nearer to the scene
    /// than the style of its name that is loaded takes over, and when it
    /// goes the next one out is loaded again. A description that no longer
    /// reads keeps the style as it was and shows the error
    /// ([`errors`](StyleRegistry::errors)); one that does replaces the
    /// style at its index, so the renderer builds it again on the next
    /// frame once it is handed this registry. The WGSL itself is polled by
    /// the pass, so a shader edit needs nothing from the host.
    ///
    /// Costs one `stat` a loaded style and one directory listing a style
    /// folder: call it a few times a second, not every frame. On the web it
    /// does nothing.
    pub(crate) fn reload_changed(reg: &mut StyleRegistry, scope: &AssetScope, reload: &mut Reload) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let current: Vec<Arc<Loaded>> = Self::users(reg).collect();
            for l in current {
                let now = modified(&l.source.toml_path);
                if now.is_none()
                    || now == *l.toml_modified.lock().unwrap_or_else(|e| e.into_inner())
                {
                    continue;
                }
                match read_source(&l.source.toml_path) {
                    Ok(source) => {
                        let name = source.name.clone();
                        Self::install(reg, source, &mut reload.messages, true);
                        tracing::info!("style '{name}': {} reloaded", shown(&l.source.toml_path));
                        reload.replaced.push(name);
                    }
                    Err(e) => {
                        // Keep drawing what was there; don't read it again
                        // until it changes once more
                        reload.messages.push(e.clone());
                        *l.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
                        *l.toml_modified.lock().unwrap_or_else(|e| e.into_inner()) = now;
                    }
                }
            }
            Self::reload_rechosen(reg, reload);
            let before: Vec<(String, PathBuf)> = Self::users(reg)
                .map(|l| (l.source.name.clone(), l.source.toml_path.clone()))
                .collect();
            // A file that didn't load and is gone takes its error with it (#425)
            reg.source_state_mut::<UserState>()
                .failed
                .retain(|path, _| modified(path).is_some());
            // New files; one that failed is tried again only once it changes,
            // so a broken new file reports once, not four times a second (the
            // load that first refused it, `load_for`'s included, stamped it)
            // The folders in the search's order, the nearest file of a name the
            // one that counts: `Project::list`'s rule, read through
            // `file_watch` so the poll never waits on the disk (#633)
            let mut seen = std::collections::HashSet::new();
            // The folders are the scope's paths alone, existing or not, so
            // they are worked out once a scope rather than every poll: the
            // working out asks the working directory and the disk
            let state = reg.source_state_mut::<UserState>();
            if state.poll_dirs.as_ref().is_none_or(|(s, _)| s != scope) {
                state.poll_dirs = Some((scope.clone(), style_dirs(scope)));
            }
            let dirs = state
                .poll_dirs
                .as_ref()
                .map(|(_, d)| d.clone())
                .unwrap_or_default();
            for dir in dirs {
                let Some(mut entries) = flint_core::file_watch::list(&dir) else {
                    continue;
                };
                entries.sort();
                for (path, _) in entries {
                    let Some(name) = AssetKind::Styles.info().name_of(&path) else {
                        continue;
                    };
                    if !seen.insert(name) || Self::loaded_from(reg, &path).is_some() {
                        continue;
                    }
                    let now = modified(&path);
                    let refused_at = reg
                        .source_state::<UserState>()
                        .and_then(|s| s.failed.get(&path))
                        .map(|f| f.modified);
                    if refused_at == Some(now) {
                        continue;
                    }
                    if let Err(e) = Self::load_file(reg, &path, &mut reload.messages) {
                        reload.messages.push(e);
                    }
                }
            }
            for l in Self::users(reg) {
                let name = &l.source.name;
                match before.iter().find(|(n, _)| n == name) {
                    None => reload.added.push(name.clone()),
                    // Another file took the name over: its parameters may differ
                    Some((_, path)) if *path != l.source.toml_path => {
                        if !reload.replaced.contains(name) {
                            reload.replaced.push(name.clone());
                        }
                    }
                    Some(_) => {}
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (reg, scope, reload);
    }

    /// The image options' folders (#558): a style with an image option that
    /// found its choices in a folder is installed again, the description
    /// read again, when the poll lists other images there than it last did,
    /// so a PNG dropped into `luts/` is offered (F4, `--style`, a scene's
    /// table) and one deleted is not. Its parameters can't have changed,
    /// so it goes in [`Reload::rechosen`], not `replaced`: the host keeps
    /// its settings. A style the `.shader.toml` poll just read is passed
    /// over: its install listed the folder.
    #[cfg(not(target_arch = "wasm32"))]
    fn reload_rechosen(reg: &mut StyleRegistry, reload: &mut Reload) {
        let current: Vec<Arc<Loaded>> = Self::users(reg).collect();
        for l in current {
            if reload.replaced.contains(&l.source.name) {
                continue;
            }
            let listed = {
                let mut folders = l.folders.lock().unwrap_or_else(|e| e.into_inner());
                let mut changed = false;
                for (option, last) in folders.iter_mut() {
                    let Some((_, o)) = l.source.options.iter().find(|(n, _)| n == option) else {
                        continue;
                    };
                    let Some(now) = listed_choices(l.source.dir(), &o.default) else {
                        continue;
                    };
                    if now != *last {
                        *last = now;
                        changed = true;
                    }
                }
                if !changed {
                    continue;
                }
                folders.clone()
            };
            match read_source(&l.source.toml_path) {
                Ok(source) => {
                    let name = source.name.clone();
                    Self::install(reg, source, &mut reload.messages, true);
                    // What the poll saw, not what the load's read listed: the
                    // next poll compares with the same answer it gave
                    if let Some(new) = Self::user(reg, &name) {
                        *new.folders.lock().unwrap_or_else(|e| e.into_inner()) = listed;
                    }
                    tracing::info!("style '{name}': an image option's folder changed");
                    reload.rechosen.push(name);
                }
                // The description itself doesn't read: the `.shader.toml`
                // poll says so when it is saved again
                Err(e) => reload.messages.push(e),
            }
        }
    }

    /// The `.shader.toml` files that didn't load, as
    /// [`errors`](StyleRegistry::errors) lists them: a file's entry stays
    /// until it loads or is deleted (the reload poll notices both).
    pub(crate) fn load_errors(reg: &StyleRegistry) -> Vec<(String, String)> {
        reg.source_state::<UserState>()
            .map(|s| {
                s.failed
                    .values()
                    .map(|f| (f.name.clone(), f.message.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The loaded styles' errors, as [`errors`](StyleRegistry::errors)
    /// lists them.
    pub(crate) fn compile_errors(reg: &StyleRegistry) -> Vec<(String, String)> {
        Self::users(reg)
            .filter_map(|l| {
                let shader = l.error.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let images = l
                    .image_error
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let error = match (shader, images) {
                    (Some(s), Some(i)) => format!("{s}\n{i}"),
                    (s, i) => s.or(i)?,
                };
                Some((l.source.name.clone(), error))
            })
            .collect()
    }

    /// Record that user style `name`'s pass panicked while it was built
    /// (the renderer caught it): it stays off, and its error says so.
    pub(crate) fn report_build_panic(reg: &StyleRegistry, name: &str) -> bool {
        let Some(l) = Self::user(reg, name) else {
            return false;
        };
        let e = format!(
            "{}: building the style panicked; it stays off until its files change",
            shown(&l.source.toml_path)
        );
        tracing::warn!("style '{name}': {e}");
        *l.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
        true
    }
}

/// The source user style `name` was read from, when `styles` holds it.
pub fn source_of(styles: &StyleRegistry, name: &str) -> Option<StyleSource> {
    Registry::user(styles, name).map(|l| l.source.clone())
}

/// An image option's choices as the reload poll sees its folder now
/// ([`image_choices`] over [`flint_core::file_watch::list`], so the frame
/// never waits on the disk, #633); `None` when the folder can't be listed
/// (or hot reload is off), which changes nothing.
#[cfg(not(target_arch = "wasm32"))]
fn listed_choices(dir: &Path, default: &str) -> Option<Vec<String>> {
    let entries = flint_core::file_watch::list(&dir.join(choice_folder(default)))?;
    let names = entries
        .into_iter()
        .filter(|(_, is_dir)| !is_dir)
        .filter_map(|(path, _)| Some(path.file_name()?.to_str()?.to_string()));
    Some(image_choices(default, names))
}

/// Read and check the description at `path` (not its shader).
pub fn read_source(path: &Path) -> Result<StyleSource, String> {
    let text =
        flint_core::vfs::read_to_string(path).map_err(|e| format!("{}: {e}", shown(path)))?;
    parse_source(&text, path)
}

/// Check `text` as the description at `path` (which needn't exist yet).
pub fn parse_source(text: &str, path: &Path) -> Result<StyleSource, String> {
    let def: ShaderStyleDef = toml::from_str(text).map_err(|e| format!("{}: {e}", shown(path)))?;
    def.check(path)
}
/// Check the style at `path` the way a host loads it, its description and
/// then its shader, without a GPU and without registering it (#416:
/// `flint style check`). `Err` is the message a host would show.
#[cfg(not(target_arch = "wasm32"))]
///
/// Every pass is checked (#412): the errors of all that fail, one after
/// another, or one report adding up the passes' loops, reads and warnings
/// (the description's notes among them). `guarded` is `None`: there's no
/// one module to build.
pub fn check_file(path: &Path) -> Result<Report, String> {
    let source = read_source(path)?;
    let mut total = Report {
        warnings: source.notes.clone(),
        ..Report::default()
    };
    let mut errors = Vec::new();
    for (i, pass) in source.passes.iter().enumerate() {
        let user = match flint_core::vfs::read_to_string(&pass.wgsl_path) {
            Ok(user) => user,
            Err(e) => {
                errors.push(format!("{}: {e}", shown(&pass.wgsl_path)));
                continue;
            }
        };
        match check_pass(&source, i, &user) {
            Ok(report) => {
                total.loops += report.loops;
                total.bounded += report.bounded;
                total.texture_reads += report.texture_reads;
                total.warnings.extend(report.warnings);
            }
            Err(e) => errors.push(e),
        }
    }
    if errors.is_empty() {
        if source.passes.len() == 1 {
            // One pass: its own report, guarded text and all
            let user = flint_core::vfs::read_to_string(&source.wgsl_path)
                .map_err(|e| format!("{}: {e}", shown(&source.wgsl_path)))?;
            let mut report = check(&source, &user)?;
            report.warnings.splice(0..0, source.notes.iter().cloned());
            return Ok(report);
        }
        Ok(total)
    } else {
        Err(errors.join("\n"))
    }
}

/// The modified time of `path` on disk, for the reload polls (native
/// only: hot reload reads the disk, never the vfs, and a bundle never
/// changes). Through `flint_core::file_watch`, which in the player never
/// waits on the disk (#633): the stamp taken at a load and the one a poll
/// compares it with must come from the same place.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn modified(path: &Path) -> Option<std::time::SystemTime> {
    flint_core::file_watch::modified(path)
}

/// Whether user WGSL calls `flint_style_blend` outside a line comment.
pub(super) fn calls_style_blend(user: &str) -> bool {
    user.lines().any(|line| {
        let code = line.split("//").next().unwrap_or("");
        code.contains("flint_style_blend")
    })
}

/// Make `source`'s descriptor and what goes with it (#742: owned, freed
/// with the last registry and pass that hold it; its names interned).
pub(super) fn build_loaded(source: StyleSource, messages: &mut Vec<String>) -> Loaded {
    // A shader that fails registers anyway: it draws a passthrough and its
    // error waits for the host, so a typo never takes a style's settings away
    messages.extend(source.notes.iter().cloned());
    let wgsl: Vec<_> = source
        .passes
        .iter()
        .map(|p| flint_core::vfs::read_to_string(&p.wgsl_path))
        .collect();
    // A shader that reads its own blend draws it (#396): the framework's
    // cross-fade would apply it twice. Decided when the description is
    // read, so a shader that starts or stops calling it takes effect at the
    // next load or `.shader.toml` edit. Any pass of several may (#412)
    let blends_itself = wgsl
        .iter()
        .any(|w| w.as_ref().is_ok_and(|user| calls_style_blend(user)));
    let pass_errors: Vec<Option<String>> = wgsl
        .into_iter()
        .enumerate()
        .map(|(i, w)| match w {
            Err(e) => Some(format!("{}: {e}", shown(&source.passes[i].wgsl_path))),
            Ok(user) => match check_pass(&source, i, &user) {
                Ok(report) => {
                    messages.extend(report.warnings);
                    None
                }
                Err(e) => Some(e),
            },
        })
        .collect();
    let error = join_errors(&pass_errors);
    messages.extend(pass_errors.into_iter().flatten());
    // Every image it may bind is there to read (a bundle that didn't pack
    // one is refused, #413); the pass decodes them when it first draws
    let mut missing_images = Vec::new();
    for image in &source.images {
        let files: Vec<&str> = match &image.file {
            Some(file) => vec![file.as_str()],
            None => source
                .options
                .iter()
                .find(|(n, _)| *n == image.name)
                .map(|(_, o)| o.choices.iter().map(String::as_str).collect())
                .unwrap_or_default(),
        };
        for file in files {
            let path = source.dir().join(file);
            if !flint_core::vfs::is_file(&path) {
                missing_images.push(format!(
                    "{}: image not found (style \"{}\", image {})",
                    shown(&path),
                    source.name,
                    image.name
                ));
            }
        }
    }
    messages.extend(missing_images.iter().cloned());
    let image_error = (!missing_images.is_empty()).then(|| missing_images.join("\n"));
    let leak = |s: String| -> &'static str { intern(&s) };
    // Each setting's label, help and `integer` ride on it (#510); a
    // colour's on its `_r` channel, as a built-in style's do
    let params: Vec<StyleParam> = source
        .params
        .iter()
        .map(|(name, p)| {
            let mut param = StyleParam::new(leak(name.clone()), p.default, p.min..=p.max);
            if let Some(label) = &p.label {
                param = param.label(leak(label.clone()));
            }
            if let Some(help) = &p.help {
                param = param.help(leak(help.clone()));
            }
            if p.integer {
                param = param.integer();
            }
            param
        })
        .collect();
    let options: Vec<StyleOption> = source
        .options
        .iter()
        .map(|(name, o)| {
            let choices: Vec<&'static str> = o.choices.iter().map(|c| leak(c.clone())).collect();
            // A fixed list (an image option's found once, here): closed, so
            // a scene naming another value is warned at load (#318)
            let mut option = StyleOption::new(
                leak(name.clone()),
                leak(o.default.clone()),
                intern_list(&choices),
            );
            if let Some(label) = &o.label {
                option = option.label(leak(label.clone()));
            }
            if let Some(help) = &o.help {
                option = option.help(leak(help.clone()));
            }
            option
        })
        .collect();
    let name = leak(source.name.clone());
    let mut built = StyleDescriptor::new(name, leak(source.label.clone()), source.stage, create);
    if let Some(component) = &source.component {
        built = built.component(leak(component.clone()));
    }
    built.params = List::from(params);
    built.options = List::from(options);
    let built = built
        .uses_mask(if source.inputs.mask {
            MaskUse::Always
        } else {
            MaskUse::Never
        })
        .needs(if source.inputs.edges {
            &[StyleNeed::Edges]
        } else {
            &[]
        })
        .feeds_bloom(source.feeds_bloom);
    let mut descriptor = if blends_itself {
        built.blends_itself()
    } else {
        built
    };
    // Each install is a generation of its own, which the chain's bind cache
    // files groups under (`StyleFrame::bind`): a replaced style (#275) builds new
    // buffers and layouts, and a group kept for the old install would bind
    // the old pass's buffers (frozen at the old values, or the wrong size
    // for a new param count). A counter, from 1: 0 is a native style's
    static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    descriptor.generation = GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let several = source.passes.len() > 1;
    let names = BindNames {
        input: leak(format!("{name} style input BG")),
        extra: leak(format!("{name} style depth/mask BG")),
        passes: source
            .passes
            .iter()
            .map(|p| PassNames {
                frame: leak(if several {
                    format!("{name} style {} frame BG", p.name)
                } else {
                    format!("{name} style frame BG")
                }),
                targets: leak(format!("{name} style {} targets BG", p.name)),
                pass: leak(if several {
                    format!("{name} style {}", p.name)
                } else {
                    format!("{name} style pass")
                }),
            })
            .collect(),
        // A target is keyed by name and format, and one asked for again at
        // the same size is the same texture (#412)
        targets: source
            .targets
            .iter()
            .map(|t| {
                let base = format!("{name}.{}", t.name);
                if t.history {
                    [leak(format!("{base}.a")), leak(format!("{base}.b"))]
                } else {
                    let one = leak(base);
                    [one, one]
                }
            })
            .collect(),
    };
    Loaded {
        descriptor,
        #[cfg(not(target_arch = "wasm32"))]
        toml_modified: Mutex::new(modified(&source.toml_path)),
        #[cfg(not(target_arch = "wasm32"))]
        folders: Mutex::new(
            source
                .options
                .iter()
                .filter(|(_, o)| o.discovered)
                .map(|(name, o)| (name.clone(), o.choices.clone()))
                .collect(),
        ),
        source,
        names,
        error: Mutex::new(error),
        image_error: Mutex::new(image_error),
    }
}
