//! Style sources (#1929, ADR 0143 "As built (#1929)"): the seam a package
//! loads styles from files through.
//!
//! The kernel's style frame draws styles; it reads no style file. A package
//! that makes styles from files a project holds (the `user-styles`
//! package's `styles/*.shader.toml`, ADR 0112) registers a [`StyleSource`]
//! on the Package API (`Registry::style_source`), every host's base
//! [`StyleRegistry`] holds it ([`StyleRegistry::add_source`]), and the
//! registry asks it wherever the hosts asked `stylize::custom` before:
//!
//! | the registry's | asks each source's |
//! |---|---|
//! | [`for_scene`](StyleRegistry::for_scene), [`load_for`](StyleRegistry::load_for), [`load_file`](StyleRegistry::load_file) | [`for_scene`](StyleSource::for_scene), [`load_file`](StyleSource::load_file) |
//! | [`reload_changed_for`](StyleRegistry::reload_changed_for) | [`reload_changed`](StyleSource::reload_changed) |
//! | [`errors`](StyleRegistry::errors), [`load_errors`](StyleRegistry::load_errors) | [`load_errors`](StyleSource::load_errors), [`compile_errors`](StyleSource::compile_errors) |
//! | [`report_build_panic`](StyleRegistry::report_build_panic) | [`report_build_panic`](StyleSource::report_build_panic) |
//! | [`poll_files_now`](StyleRegistry::poll_files_now) | [`poll_files_now`](StyleSource::poll_files_now) |
//! | [`check_file`](StyleRegistry::check_file), [`packed_files`](StyleRegistry::packed_files) | the same, without a GPU |
//!
//! A style a source loads is an [`OwnedStyle`]: its descriptor and what the
//! source keeps with it, which the registry holds as a [`Style`] and the
//! source reads back by downcasting ([`OwnedStyle::into_any`]). What a
//! source keeps between calls beside its styles (the files that didn't
//! load, the folders it polls) is its state in the registry
//! ([`StyleRegistry::source_state_mut`]), cloned with it.
//!
//! A registry with no source loads nothing from files. When a host noted
//! which package brings one ([`StyleRegistry::note_missing_source`]: a
//! build without it, or a project's `[packages]` leaving it out), each
//! style file a scene can see is noted missing under that package, so a
//! table naming the style is told which package it needs rather than that
//! the style is unknown.

use super::{Style, StyleDescriptor, StyleRegistry};
use flint_core::project::{AssetKind, AssetScope};
use std::any::Any;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A style a [`StyleSource`] loaded: its descriptor and what the source
/// keeps with it (its description, errors, bind names), shared by the
/// registries that hold it and the pass built from it, and freed with the
/// last of them (#742).
pub trait OwnedStyle: Send + Sync + 'static {
    /// The descriptor the registry hands out.
    fn descriptor(&self) -> &StyleDescriptor;

    /// Itself, for its source to downcast (`Arc::downcast`).
    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync>;

    /// Where it comes from, for a host's hover text: its files, one a line.
    fn describe(&self) -> String;
}

/// A package's style loader: what [`StyleRegistry`] asks in place of the
/// kernel reading style files itself (module docs).
pub trait StyleSource: Sync + 'static {
    /// Put the styles `scope` can see into `next`, which holds `from`'s
    /// native styles: a style `from` loaded from a file unchanged since may
    /// be shared rather than read again. Load errors and check warnings go
    /// to `messages`.
    fn for_scene(
        &self,
        from: &StyleRegistry,
        next: &mut StyleRegistry,
        scope: &AssetScope,
        messages: &mut Vec<String>,
    );

    /// Load the style `path` describes into `registry`: `Ok(false)` when
    /// the file isn't this source's.
    fn load_file(
        &self,
        registry: &mut StyleRegistry,
        path: &Path,
        messages: &mut Vec<String>,
    ) -> Result<bool, String>;

    /// Hot reload (natively): read again what changed on disk in the
    /// folders `scope` searches, into `reload`.
    fn reload_changed(&self, registry: &mut StyleRegistry, scope: &AssetScope, reload: &mut Reload);

    /// The files that didn't load: `(style, message)`.
    fn load_errors(&self, registry: &StyleRegistry) -> Vec<(String, String)>;

    /// The loaded styles' current errors: `(style, message)`.
    fn compile_errors(&self, registry: &StyleRegistry) -> Vec<(String, String)>;

    /// Record that style `name`'s pass panicked while built: `true` when
    /// it is this source's.
    fn report_build_panic(&self, registry: &StyleRegistry, name: &str) -> bool;

    /// Have every style of this source look at its files at its next draw.
    fn poll_files_now(&self);

    /// Check the style file at `path` without a GPU: `Ok` with its
    /// warnings, `Err` with its errors; `None` when it isn't this source's.
    fn check_file(&self, path: &Path) -> Option<Result<Vec<String>, String>>;

    /// The files a bundle packs beside the style file at `path` (read
    /// through the vfs), each `(path, text)`.
    fn packed_files(&self, path: &Path) -> Vec<(PathBuf, String)>;
}

/// What [`StyleRegistry::reload_changed_for`] did.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Reload {
    /// Styles whose description was read again and replaced (new
    /// parameters, a new stage, another shader). A host re-reads its
    /// scene's `[post_process.styles.<name>]` for each, since the tables
    /// were checked against the old parameters.
    pub replaced: Vec<String>,
    /// Styles found in a style folder for the first time.
    pub added: Vec<String>,
    /// Styles installed again because an image option's folder holds other
    /// images now (#558): the same parameters with other choices, so a host
    /// hands the renderer the registry but keeps the settings it has.
    pub rechosen: Vec<String>,
    /// Load errors and check warnings, one line each.
    pub messages: Vec<String>,
}

impl Reload {
    /// Whether the registry changed.
    pub fn changed(&self) -> bool {
        !self.replaced.is_empty() || !self.added.is_empty() || !self.rechosen.is_empty()
    }
}

/// Re-read the settings of each style `reload` touched from `authored`
/// (the scene's `[post_process]`, parsed again now that the registry
/// knows their new parameters) into `config`, leaving every other style as
/// the host has it (#275).
pub fn refresh_settings(
    config: &mut crate::postprocess::PostProcessConfig,
    authored: &crate::postprocess::PostProcessConfig,
    reload: &Reload,
) {
    for name in reload.replaced.iter().chain(&reload.added) {
        config.styles.restore(name, &authored.styles);
    }
}

/// The folders a scene finds style files in, nearest first: `styles/` in
/// the scene's directory, in each directory above it up to the project
/// root, then in the mounted engine (ADR 0114; [`AssetKind::Styles`]).
pub fn style_dirs(scope: &AssetScope) -> Vec<PathBuf> {
    scope.search_dirs(AssetKind::Styles)
}

/// Whether `path` is a style file by its name (`<name>.shader.toml`,
/// [`AssetKind::Styles`]).
pub fn is_style_file(path: &Path) -> bool {
    AssetKind::Styles.info().name_of(path).is_some()
}

/// A source's state in a registry, cloned with it.
pub(crate) trait SourceState: Any + Send + Sync {
    fn clone_box(&self) -> Box<dyn SourceState>;
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<T: Any + Clone + Send + Sync> SourceState for T {
    fn clone_box(&self) -> Box<dyn SourceState> {
        Box::new(self.clone())
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

impl Clone for Box<dyn SourceState> {
    fn clone(&self) -> Self {
        (**self).clone_box()
    }
}

/// The style-source half of a [`StyleRegistry`] (#1929): its sources, their
/// state, their styles, and what the hosts asked `stylize::custom` before.
impl StyleRegistry {
    /// Load styles from files through `source` from now on (a package's,
    /// `Registry::style_source`). The same source again changes nothing.
    pub fn add_source(&mut self, source: &'static dyn StyleSource) {
        if !self.sources.iter().any(|s| std::ptr::addr_eq(*s, source)) {
            self.sources.push(source);
        }
    }

    /// Whether any source loads styles from files into this registry.
    pub fn has_source(&self) -> bool {
        !self.sources.is_empty()
    }

    /// Note that package `package` brings a style source this registry
    /// doesn't hold, `why`: a scene's style files are then noted missing as
    /// its ([`for_scene`](Self::for_scene)), so a table naming one hears
    /// which package it needs.
    pub fn note_missing_source(&mut self, package: &str, why: &str) {
        if self.missing_source.is_none() {
            self.missing_source = Some((package.to_string(), why.to_string()));
        }
    }

    /// The package a missing style source is, and why it's missing, when a
    /// host noted one and no source is here.
    pub fn missing_source(&self) -> Option<(&str, &str)> {
        if self.has_source() {
            return None;
        }
        self.missing_source
            .as_ref()
            .map(|(p, w)| (p.as_str(), w.as_str()))
    }

    /// A source's state of type `T` in this registry, if it made one.
    pub fn source_state<T: Any + Clone + Send + Sync>(&self) -> Option<&T> {
        self.states
            .iter()
            .find_map(|s| (**s).as_any().downcast_ref::<T>())
    }

    /// A source's state of type `T`, made at its default the first time.
    /// Cloned with the registry; a fresh one for [`natives`](Self::natives).
    pub fn source_state_mut<T: Any + Clone + Default + Send + Sync>(&mut self) -> &mut T {
        let at = match self.states.iter().position(|s| (**s).as_any().is::<T>()) {
            Some(at) => at,
            None => {
                self.states.push(Box::new(T::default()));
                self.states.len() - 1
            }
        };
        // Through the box: the box is a `SourceState` too (the blanket impl)
        (*self.states[at])
            .as_any_mut()
            .downcast_mut::<T>()
            .expect("the state found by its type")
    }

    /// Add a style a source loaded: after the styles held, or with
    /// `replace`, where the owned style of its name stands (#275). The old
    /// install's groups bind the old pass's buffers and no one asks for them
    /// again: a renderer drawing with this registry drops them at its next
    /// frame, since its registry no longer holds that install (#427, #1271).
    pub fn install_owned(&mut self, style: Arc<dyn OwnedStyle>, replace: bool) {
        let name = style.descriptor().name;
        let at = self
            .styles
            .iter()
            .position(|s| replace && s.is_user() && s.name == name);
        match at {
            Some(i) => self.styles[i] = Style::owned(style),
            None => self.styles.push(Style::owned(style)),
        }
    }

    /// Every style a source loaded, in load order.
    pub fn owned_styles(&self) -> impl Iterator<Item = &Arc<dyn OwnedStyle>> + '_ {
        self.styles.iter().filter_map(Style::owned_style)
    }

    /// The style a source loaded called `name`.
    pub fn owned(&self, name: &str) -> Option<&Arc<dyn OwnedStyle>> {
        self.style(name).and_then(Style::owned_style)
    }

    /// The native styles (built-ins and the game's) with the styles `scope`
    /// can see: what a host draws a scene with. Each source loads its own;
    /// a style `self` already loaded from a file unchanged since is shared
    /// rather than read again, so a transition between two scenes of one
    /// folder keeps its built passes; one only another scene could see is
    /// not in the result (#426). With no source, each style file is noted
    /// missing under the package a host named
    /// ([`note_missing_source`](Self::note_missing_source)). Returns the
    /// registry and the sources' messages.
    pub fn for_scene(&self, scope: &AssetScope) -> (StyleRegistry, Vec<String>) {
        let mut next = self.natives();
        let mut messages = Vec::new();
        for source in self.sources.clone() {
            source.for_scene(self, &mut next, scope, &mut messages);
        }
        next.note_unloaded_style_files(scope);
        (next, messages)
    }

    /// [`for_scene`](Self::for_scene) for a scene at `scene_path`, its
    /// project found from there.
    pub fn for_scene_path(&self, scene_path: &Path) -> (StyleRegistry, Vec<String>) {
        self.for_scene(&AssetScope::for_scene(scene_path))
    }

    /// With no source, each style file `scope` lists is a style a missing
    /// package brings.
    fn note_unloaded_style_files(&mut self, scope: &AssetScope) {
        let Some((package, why)) = self
            .missing_source()
            .map(|(p, w)| (p.to_string(), w.to_string()))
        else {
            return;
        };
        for listed in scope.list(AssetKind::Styles) {
            if let Some(name) = AssetKind::Styles.info().name_of(&listed.path) {
                self.note_missing(&name, &package, &why);
            }
        }
    }

    /// [`load_for`](Self::load_for) for a host that kept only the scene's
    /// directory: the project is found from it.
    pub fn load_dir(&mut self, scene_dir: &Path) -> Vec<String> {
        self.load_for(&AssetScope::for_dir(scene_dir))
    }

    /// Load every style file a scene can see into this registry, in place
    /// (the project's one search from `scope`, `Project::list`). Call it
    /// before the scene's `[post_process]` is read against this registry,
    /// or its tables name an unknown style. Returns one message for each
    /// file that couldn't be loaded and each warning a check raised.
    pub fn load_for(&mut self, scope: &AssetScope) -> Vec<String> {
        let mut messages = Vec::new();
        for listed in scope.list(AssetKind::Styles) {
            if let Err(e) = self.load_file(&listed.path, &mut messages) {
                messages.push(e);
            }
        }
        self.note_unloaded_style_files(scope);
        messages
    }

    /// Load the style `path` describes through the first source that takes
    /// it: new, or in place of the style of its name loaded from another
    /// file. A file no source takes loads nothing.
    pub fn load_file(&mut self, path: &Path, messages: &mut Vec<String>) -> Result<(), String> {
        for source in self.sources.clone() {
            if source.load_file(self, path, messages)? {
                break;
            }
        }
        Ok(())
    }

    /// Hot reload (#275), natively: each source reads again what changed on
    /// disk in the folders `scope` searches and loads what is new there.
    /// The renderer builds a replaced style again on the next frame once it
    /// is handed this registry. Call it a few times a second, not every
    /// frame. On the web, and with no source, it does nothing.
    pub fn reload_changed_for(&mut self, scope: &AssetScope) -> Reload {
        let mut reload = Reload::default();
        for source in self.sources.clone() {
            source.reload_changed(self, scope, &mut reload);
        }
        reload
    }

    /// [`reload_changed_for`](Self::reload_changed_for) for a host that kept
    /// only the scene's directory. The project is found from it each call:
    /// a host that polls holds an [`AssetScope`].
    pub fn reload_changed(&mut self, scene_dir: &Path) -> Reload {
        #[cfg(not(target_arch = "wasm32"))]
        return self.reload_changed_for(&AssetScope::for_dir(scene_dir));
        #[cfg(target_arch = "wasm32")]
        {
            let _ = scene_dir;
            Reload::default()
        }
    }

    /// Every style a source loads with its current error, for a host to show
    /// (a console line, an overlay): `(style, message)`. First each file
    /// that didn't load, then each loaded style whose shader, images or
    /// description fail. Empty when all of them load and compile.
    pub fn errors(&self) -> Vec<(String, String)> {
        let mut all = self.load_errors();
        for source in &self.sources {
            all.extend(source.compile_errors(self));
        }
        all
    }

    /// The style files that didn't load, as [`errors`](Self::errors) lists
    /// them: a file's entry stays until it loads or is deleted.
    pub fn load_errors(&self) -> Vec<(String, String)> {
        self.sources
            .iter()
            .flat_map(|s| s.load_errors(self))
            .collect()
    }

    /// Record that style `name`'s pass panicked while it was built (the
    /// renderer caught it): it stays off, and its error says so.
    pub fn report_build_panic(&self, name: &str) {
        for source in &self.sources {
            if source.report_build_panic(self, name) {
                return;
            }
        }
    }

    /// Have every loaded style's pass look at its files at its next draw,
    /// whatever its frame count (#432): what a host drawing one frame a
    /// save (`flint render --watch`) calls before the frame.
    pub fn poll_files_now(&self) {
        for source in &self.sources {
            source.poll_files_now();
        }
    }

    /// Check the style file at `path` without a GPU, as a host loads it:
    /// `Ok` with its warnings, `Err` with its errors; `None` when no source
    /// here reads it.
    pub fn check_file(&self, path: &Path) -> Option<Result<Vec<String>, String>> {
        self.sources.iter().find_map(|s| s.check_file(path))
    }

    /// The files a bundle packs beside the style file at `path`.
    pub fn packed_files(&self, path: &Path) -> Vec<(PathBuf, String)> {
        self.sources
            .iter()
            .flat_map(|s| s.packed_files(path))
            .collect()
    }
}
