//! The style registry as a value (#742): the built-ins, the styles a game
//! registers in Rust (#419) and the user styles a scene can see (#274),
//! owned by whoever draws with it (a `SceneRenderer`, the player, a
//! command) rather than by the process.
//!
//! Until #742 the registry was one leaked snapshot for the process: two
//! scenes in one process (a transition, `flint goldens`, an A/B, tests)
//! shared one namespace, so the second scene's `glow` replaced the
//! first's; every user style install leaked its descriptor and slices; and
//! a hot reload leaked another. Now:
//!
//! - A [`StyleRegistry`] is a value. Two of them can hold two user styles
//!   of one name from two folders, and drawing with one never touches the
//!   other. Cloning one is cheap (the user styles are shared `Arc`s).
//! - A user style's descriptor lives in an `Arc` with the rest of what was
//!   loaded for it ([`Style`]); a reload replaces the `Arc` in the
//!   registry, and the old one is freed when the last pass built from it
//!   is rebuilt.
//! - A style's identity is its name and [`generation`](StyleDescriptor::generation)
//!   (0 for a built-in or game style, a new number for each user install),
//!   never a descriptor's address.
//! - Indices ([`StyleRegistry::index_of`], the owner table the GPU reads)
//!   are positions in the registry the frame is drawn with, so they depend
//!   on what that registry holds, not on what else the process loaded.
//!
//! What is still the process's: the built-in list (a `static` slice of the
//! style modules' `static STYLE`s, compiled in), the counter that numbers
//! installs, and [`intern`]'s pool of the user styles' names and labels,
//! keyed by content, so a reload that changes none of them adds nothing.

use super::source::{OwnedStyle, SourceState, StyleSource};
use super::{ownership, StyleDescriptor, StyleStage};
use crate::postprocess::PostProcessConfig;
use crate::style_mask::StyleIds;
use std::sync::Arc;

/// A slice a descriptor holds (its parameters, options or an option's
/// choices): a built-in's `'static` one, or a user style's own, freed with
/// it. Reads as the slice it holds.
pub enum List<T: 'static> {
    Static(&'static [T]),
    Shared(Arc<[T]>),
}

impl<T> List<T> {
    /// The empty list, for `const` descriptors.
    pub const EMPTY: List<T> = List::Static(&[]);
}

impl<T> std::ops::Deref for List<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        match self {
            List::Static(s) => s,
            List::Shared(s) => s,
        }
    }
}

impl<T> Clone for List<T> {
    fn clone(&self) -> Self {
        match self {
            List::Static(s) => List::Static(s),
            List::Shared(s) => List::Shared(s.clone()),
        }
    }
}

impl<'a, T> IntoIterator for &'a List<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for List<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<T> From<Vec<T>> for List<T> {
    fn from(v: Vec<T>) -> Self {
        List::Shared(v.into())
    }
}

/// `text` as a `&'static str`: the same pointer for the same text, made
/// once (#742). A user style's name, label, parameter and option names,
/// help lines, choices and pass labels are read as `&'static str` wherever
/// a built-in's are (bind cache keys, GPU timer labels, F4), so they come
/// from here. The pool only grows with text it hasn't seen: loading or
/// reloading a style whose names didn't change adds nothing, and
/// descriptors themselves are never kept here.
pub fn intern(text: &str) -> &'static str {
    static POOL: std::sync::Mutex<std::collections::BTreeSet<&'static str>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(found) = pool.get(text) {
        return found;
    }
    let made: &'static str = Box::leak(text.to_owned().into_boxed_str());
    pool.insert(made);
    made
}

/// `items` as a `&'static` list: the same slice for the same strings, made
/// once (#742), as [`intern`] does for one. A user style's option choices.
pub fn intern_list(items: &[&str]) -> &'static [&'static str] {
    // A few lists a style: a walk is enough
    static POOL: std::sync::Mutex<Vec<&'static [&'static str]>> = std::sync::Mutex::new(Vec::new());
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(found) = pool.iter().find(|p| **p == items) {
        return found;
    }
    let made: Vec<&'static str> = items.iter().map(|s| intern(s)).collect();
    let made: &'static [&'static str] = Box::leak(made.into_boxed_slice());
    pool.push(made);
    made
}

/// One registered style: a built-in's or a game's `static` descriptor, or
/// one a style source loaded (a user style, #1929: [`OwnedStyle`]), held
/// with what the source keeps for it. Reads as its [`StyleDescriptor`].
#[derive(Clone)]
pub struct Style(Kind);

#[derive(Clone)]
enum Kind {
    Native(&'static StyleDescriptor),
    Owned(Arc<dyn OwnedStyle>),
}

impl Style {
    /// A built-in's or a game's descriptor.
    pub fn native(descriptor: &'static StyleDescriptor) -> Self {
        Style(Kind::Native(descriptor))
    }

    /// A style a style source loaded ([`OwnedStyle`], #1929).
    pub fn owned(style: Arc<dyn OwnedStyle>) -> Self {
        Style(Kind::Owned(style))
    }

    /// The descriptor.
    pub fn descriptor(&self) -> &StyleDescriptor {
        match &self.0 {
            Kind::Native(d) => d,
            Kind::Owned(o) => o.descriptor(),
        }
    }

    /// What its style source keeps for a loaded style (its description,
    /// errors and bind names); `None` for a native one.
    pub fn owned_style(&self) -> Option<&Arc<dyn OwnedStyle>> {
        match &self.0 {
            Kind::Native(_) => None,
            Kind::Owned(o) => Some(o),
        }
    }

    /// Whether a style source loaded it from a file (a user `.shader.toml`
    /// style), not a native one.
    pub fn is_user(&self) -> bool {
        matches!(self.0, Kind::Owned(_))
    }

    /// Whether `self` and `other` are the same install of the same style:
    /// one name and one [`generation`](StyleDescriptor::generation).
    pub fn same(&self, other: &Style) -> bool {
        self.name == other.name && self.generation == other.generation
    }
}

impl std::ops::Deref for Style {
    type Target = StyleDescriptor;
    fn deref(&self) -> &StyleDescriptor {
        self.descriptor()
    }
}

impl std::fmt::Debug for Style {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Style({}#{})", self.name, self.generation)
    }
}

/// The styles a frame can draw, in chain order: the built-ins, then each
/// game style in the order it was registered and each user style in the
/// order it was loaded (#742, module docs).
///
/// [`StyleRegistry::new`] holds the built-ins alone.
/// [`register`](Self::register) adds a game's Rust style;
/// [`load_for`](Self::load_for) a scene's user styles and
/// [`for_scene`](Self::for_scene) a copy with another scene's in their
/// place; [`reload_changed_for`](Self::reload_changed_for) their hot
/// reload. A host that draws hands it to its renderer
/// (`SceneBinding`, `SceneRenderer::set_styles`) and parses the scene's
/// `[post_process]` against the same one.
#[derive(Clone)]
pub struct StyleRegistry {
    pub(crate) styles: Vec<Style>,
    /// The names of the game's styles ([`register`](Self::register)), in
    /// the order registered.
    game: Vec<&'static str>,
    /// The styles a package registered ([`register_from`](Self::register_from),
    /// ADR 0143 decision 5): each name with its package. Every one is in
    /// `game` too.
    packaged: Vec<(&'static str, &'static str)>,
    /// Styles a package brings that this registry doesn't hold, each with
    /// its package and why (#1915: a build without it, or a project's
    /// `[packages]` leaving it out): what a table or `--style` naming one
    /// is told instead of an unknown style's list.
    missing: Vec<(String, String, String)>,
    /// The style sources that load styles from files into it (#1929: the
    /// `user-styles` package's), asked in this order.
    pub(crate) sources: Vec<&'static dyn StyleSource>,
    /// What each source keeps beside its styles (the files that didn't
    /// load, the folders it polls), one value a type
    /// ([`source_state_mut`](Self::source_state_mut)).
    pub(crate) states: Vec<Box<dyn SourceState>>,
    /// The package a style source this registry lacks is, and why, when a
    /// host noted one ([`note_missing_source`](Self::note_missing_source)).
    pub(crate) missing_source: Option<(String, String)>,
}

impl Default for StyleRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for StyleRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.styles.iter()).finish()
    }
}

impl StyleRegistry {
    /// The styles compiled into the engine, nothing else.
    pub fn new() -> Self {
        Self {
            styles: super::builtins().iter().map(|d| Style::native(d)).collect(),
            game: Vec::new(),
            packaged: Vec::new(),
            missing: Vec::new(),
            sources: Vec::new(),
            states: Vec::new(),
            missing_source: None,
        }
    }

    /// A registry with no style in it, built-in or other: what a game that
    /// lists no style package draws with once the styles leave the kernel
    /// (ADR 0143). The post chain draws with it and makes no style target
    /// (#1912).
    pub fn empty() -> Self {
        Self {
            styles: Vec::new(),
            game: Vec::new(),
            packaged: Vec::new(),
            missing: Vec::new(),
            sources: Vec::new(),
            states: Vec::new(),
            missing_source: None,
        }
    }

    /// A copy holding only the native styles (built-ins and the game's),
    /// with the same style sources and none of their state: what
    /// [`for_scene`](Self::for_scene) loads a scene's user styles into.
    pub fn natives(&self) -> Self {
        Self {
            styles: self
                .styles
                .iter()
                .filter(|s| !s.is_user())
                .cloned()
                .collect(),
            game: self.game.clone(),
            packaged: self.packaged.clone(),
            missing: self.missing.clone(),
            sources: self.sources.clone(),
            states: Vec::new(),
            missing_source: self.missing_source.clone(),
        }
    }

    /// Add a style written in Rust outside the engine: a game binary's own
    /// (#419). From then on it is a style like a built-in for whoever
    /// draws with this registry: F4 lists it, `--style <name>` and
    /// `[post_process.styles.<name>]` switch it on, `--list-styles` names
    /// it with `"source": "game"`.
    ///
    /// Build the descriptor as the engine's styles are, a `static` made with
    /// [`StyleDescriptor::new`] and its setters (they are `const`, so a field
    /// the engine adds later gets its default there and the game's code still
    /// builds, #366):
    ///
    /// ```ignore
    /// static CYANOTYPE: StyleDescriptor =
    ///     StyleDescriptor::new("cyanotype", "Cyanotype", StyleStage::Display, create)
    ///         .params(&[StyleParam::new("exposure", 1.0, 0.25..=3.0)]);
    ///
    /// styles.register(&CYANOTYPE)?;
    /// ```
    ///
    /// Register before the scene's tables are read against the registry: a
    /// table naming a style it doesn't know is dropped with a warning. A
    /// game that embeds `PlayerApp` returns the descriptor from
    /// `PlayerExtension::styles` instead, and `add_extension` registers it
    /// in the player's registry.
    ///
    /// The name must be lowercase letters, digits and `_`, and new: a
    /// built-in, a user style already loaded or another game style of that
    /// name is refused, as is a per-entity `component` another style
    /// already takes. Registering the same descriptor again is accepted and
    /// changes nothing. A user `.shader.toml` style can't take a game
    /// style's name afterwards, and a hot reload never replaces one.
    pub fn register(&mut self, descriptor: &'static StyleDescriptor) -> Result<(), String> {
        let name = descriptor.name;
        if !super::is_identifier(name) {
            return Err(format!(
                "style name \"{name}\" must start with a lowercase letter and hold only \
                 lowercase letters, digits and _"
            ));
        }
        if let Some(existing) = self.find(name) {
            if std::ptr::eq(existing, descriptor) {
                return Ok(());
            }
            let what = if super::is_builtin(name) {
                "a built-in style"
            } else if self.is_game_style(name) {
                "a style the game has already registered"
            } else {
                "a user style already loaded (styles/*.shader.toml)"
            };
            return Err(format!(
                "style \"{name}\" is {what}; pick another name. Registered: {}",
                self.names().join(", ")
            ));
        }
        if let Some(component) = descriptor.component {
            if let Some(other) = self.iter().find(|d| d.component == Some(component)) {
                return Err(format!(
                    "style \"{name}\": component \"{component}\" is already style \"{}\"'s",
                    other.name
                ));
            }
        }
        // Before the user styles, so a game style keeps its place in the
        // chain whatever a scene loads
        let at = self
            .styles
            .iter()
            .position(Style::is_user)
            .unwrap_or(self.styles.len());
        self.styles.insert(at, Style::native(descriptor));
        self.game.push(name);
        // Its old flat keys and its shading boil, for the run (ADR 0143
        // decision 4)
        super::note_known(descriptor);
        Ok(())
    }

    /// [`register`](Self::register) a style package `package` brings
    /// (ADR 0143 decision 5, #1915): a game style to the registry, which
    /// also knows whose it is ([`package_of`](Self::package_of)). A
    /// package's style keeps the chain place it had as a built-in through
    /// its `default_order`, so it takes no game style's rank
    /// ([`rank`](Self::rank)).
    pub fn register_from(
        &mut self,
        package: &'static str,
        descriptor: &'static StyleDescriptor,
    ) -> Result<(), String> {
        let again = self.find(descriptor.name).is_some();
        self.register(descriptor)?;
        if !again {
            self.packaged.push((descriptor.name, package));
        }
        Ok(())
    }

    /// Drop every style of a package `left_out` names (a project's
    /// `[packages]` leaving it out, #1915): a scene then reads its table as
    /// a style the registry doesn't have. The game's own and user styles
    /// stay.
    pub fn leave_out_packages(&mut self, left_out: impl Fn(&str) -> bool) {
        let gone: Vec<&'static str> = self
            .packaged
            .iter()
            .filter(|(_, package)| left_out(package))
            .map(|(style, _)| *style)
            .collect();
        if gone.is_empty() {
            return;
        }
        for (style, package) in &self.packaged {
            if gone.contains(style) {
                self.missing.push((
                    style.to_string(),
                    package.to_string(),
                    "[packages] in flint.toml leaves it out".to_string(),
                ));
            }
        }
        self.styles.retain(|s| !gone.contains(&s.name));
        self.game.retain(|name| !gone.contains(name));
        self.packaged.retain(|(style, _)| !gone.contains(style));
    }

    /// Note that style `style` is package `package`'s and this registry
    /// doesn't hold it, `why` (`this build has no part of it`): a table or
    /// `--style` naming it is told so ([`missing`](Self::missing)). A style
    /// it holds, or one noted already, is passed over.
    pub fn note_missing(&mut self, style: &str, package: &str, why: &str) {
        if self.find(style).is_some() || self.missing.iter().any(|(s, _, _)| s == style) {
            return;
        }
        self.missing
            .push((style.to_string(), package.to_string(), why.to_string()));
    }

    /// Why style `name` isn't here, when a host noted it
    /// ([`note_missing`](Self::note_missing)): `the `invert` package's
    /// style, and this build has no part of it`.
    pub fn missing(&self, name: &str) -> Option<String> {
        self.missing
            .iter()
            .find(|(style, _, _)| style == name)
            .map(|(_, package, why)| format!("the `{package}` package's style, and {why}"))
    }

    /// [`missing`](Self::missing) as a clause for an unknown style's
    /// message (#1917): ` (the `ascii` package's style, and [packages] in
    /// flint.toml leaves it out)`, or nothing when no host noted it.
    pub fn missing_clause(&self, name: &str) -> String {
        self.missing(name)
            .map(|why| format!(" ({why})"))
            .unwrap_or_default()
    }

    /// The style that draws debug view `mode` ([`StyleDescriptor::debug_view`],
    /// #1982), the first registered, with its view; `None` when no style
    /// this registry holds draws it.
    pub fn debug_view(
        &self,
        mode: crate::DebugMode,
    ) -> Option<(&StyleDescriptor, super::DebugView)> {
        self.iter()
            .find_map(|d| d.debug_view.filter(|v| v.mode == mode).map(|v| (d, v)))
    }

    /// The styles that keep their glyph grid as text
    /// ([`StyleDescriptor::keeps_text`], #1982), in registration order.
    pub fn text_styles(&self) -> impl Iterator<Item = &StyleDescriptor> {
        self.iter().filter(|d| d.keeps_text)
    }

    /// The package whose style `name` is, when a package registered it
    /// ([`register_from`](Self::register_from)).
    pub fn package_of(&self, name: &str) -> Option<&'static str> {
        self.packaged
            .iter()
            .find(|(style, _)| *style == name)
            .map(|(_, package)| *package)
    }

    /// Where the style at registry index `index` stands in its stage's
    /// chain when nothing orders it ([`chain_order`](super::chain_order)'s
    /// last answer, #299): a built-in its index, and a game's or a user's
    /// style [`OPEN_RANK`](super::OPEN_RANK) on, counting the game and user
    /// styles before it but not the packages' (which carry their old
    /// built-in place as `default_order`). So a scene's `order = n` means
    /// what it did before the styles left the kernel, whichever style
    /// packages a game lists (ADR 0143 decision 4).
    pub fn rank(&self, index: usize) -> usize {
        let built_in = super::builtins().len();
        if index < built_in.min(self.styles.len()) && super::is_builtin(self.styles[index].name) {
            return index;
        }
        let before = self.styles[..index.min(self.styles.len())]
            .iter()
            .filter(|s| !super::is_builtin(s.name) && self.package_of(s.name).is_none())
            .count();
        super::OPEN_RANK + before
    }

    /// Whether `name` is a style the game registered in Rust
    /// ([`register`](Self::register)).
    pub fn is_game_style(&self, name: &str) -> bool {
        self.game.contains(&name)
    }

    /// Whether `name` is written in Rust: a built-in or a game's style, not
    /// a user `.shader.toml` one.
    pub fn is_native(&self, name: &str) -> bool {
        super::is_builtin(name) || self.is_game_style(name)
    }

    /// Whether `name` is a loaded user style (a `.shader.toml`'s), not a
    /// built-in or a game's.
    pub fn is_user_style(&self, name: &str) -> bool {
        self.style(name).is_some_and(Style::is_user)
    }

    /// Whether a user style it holds is install `generation`
    /// ([`StyleDescriptor::generation`]): a renderer keeps the bind groups
    /// of the installs its registry holds and drops the rest (#1271).
    pub fn holds_install(&self, generation: u64) -> bool {
        self.styles
            .iter()
            .any(|s| s.is_user() && s.generation == generation)
    }

    /// Every registered style, in chain order.
    pub fn styles(&self) -> &[Style] {
        &self.styles
    }

    /// Every registered style's descriptor, in chain order.
    pub fn iter(&self) -> impl Iterator<Item = &StyleDescriptor> + '_ {
        self.styles.iter().map(Style::descriptor)
    }

    pub fn len(&self) -> usize {
        self.styles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.styles.is_empty()
    }

    /// The style called `name`.
    pub fn style(&self, name: &str) -> Option<&Style> {
        self.styles.iter().find(|s| s.name == name)
    }

    /// The descriptor of the style called `name`.
    pub fn find(&self, name: &str) -> Option<&StyleDescriptor> {
        self.style(name).map(Style::descriptor)
    }

    /// Where style `name` stands in the registry.
    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.styles.iter().position(|s| s.name == name)
    }

    /// The registered names, for messages.
    pub fn names(&self) -> Vec<&'static str> {
        self.styles.iter().map(|s| s.name).collect()
    }

    /// Whether any style on this frame reads the style albedo (#869), so
    /// the renderer draws it after the scene pass.
    pub fn any_uses_albedo(&self, config: &PostProcessConfig, ids: &StyleIds) -> bool {
        config.enabled
            && self
                .iter()
                .any(|d| d.is_on(config, ids) && d.uses_albedo.now(config, ids))
    }

    /// Whether any style on this frame reads the entity style mask: one
    /// asks for it, or one that [`yields`](StyleDescriptor::yields) is on
    /// while another running style owns an entity's pixels (#384).
    pub fn any_uses_mask(&self, config: &PostProcessConfig, ids: &StyleIds) -> bool {
        config.enabled
            && self.iter().any(|d| {
                d.reads_mask(config, ids)
                    || (d.yields
                        && d.is_on(config, ids)
                        && !self.foreign_ids(d, config, ids).is_empty())
            })
    }

    /// Which style owns each mask id this frame (#384), by index in this
    /// registry, [`ownership::NONE`] for none: the style its variant names,
    /// when that style is registered and on and the variant isn't an
    /// opt-out. A faded id (#400: its entities all at blend 0) keeps its
    /// style as owner though the style is off for it, so a whole-frame
    /// style leaves the prop as it came, as it did while the faded style
    /// still ran; a style off everywhere (#376) owns nothing, so its props
    /// are plain scene to every other style. Id 0 (unstyled) is always
    /// none; the table has a slot for every id (#740: it held 256, and ids
    /// past them were silently the whole frame's).
    pub fn owner_table(&self, config: &PostProcessConfig, ids: &StyleIds) -> Vec<u32> {
        let mut table = vec![ownership::NONE; ids.len() + 1];
        for (id, _) in ids.iter() {
            let slot = &mut table[id as usize];
            let Some(v) = ids.variant(id) else {
                continue;
            };
            if v.off {
                continue;
            }
            if let Some(i) = self.iter().position(|d| {
                d.name == v.style
                    && !config.styles.is_off_everywhere(d.name)
                    && (ids.is_faded(id) || d.is_on(config, ids))
            }) {
                *slot = i as u32;
            }
        }
        table
    }

    /// The mask ids another running style owns this frame (#384), in id
    /// order: ids whose variant names a registered style other than `d`
    /// that is on ([`StyleDescriptor::is_on`]), opt-outs aside. A style
    /// that [`yields`](StyleDescriptor::yields) leaves their pixels as its
    /// input had them.
    pub fn foreign_ids(
        &self,
        d: &StyleDescriptor,
        config: &PostProcessConfig,
        ids: &StyleIds,
    ) -> Vec<u16> {
        let table = self.owner_table(config, ids);
        let me = self.index_of(d.name).map(|i| i as u32);
        (1..table.len())
            .filter(|&id| table[id] != ownership::NONE && Some(table[id]) != me)
            .map(|id| id as u16)
            .collect()
    }

    /// Every registered style of `stage`, in the order its chain would run
    /// them under `config` (on or not), with each one's
    /// [`chain_order`](super::chain_order). What the F4 menu lists;
    /// [`StyleSet::active`](super::StyleSet::active) keeps the ones that
    /// are on.
    pub fn stage_chain(
        &self,
        stage: StyleStage,
        config: &PostProcessConfig,
    ) -> Vec<(&StyleDescriptor, f32)> {
        let mut chain: Vec<(&StyleDescriptor, (f32, f32))> = self
            .iter()
            .enumerate()
            .filter(|(_, d)| d.stage == stage)
            .map(|(i, d)| {
                let rank = self.rank(i);
                let key = (
                    super::chain_order(rank, d, config),
                    super::unordered_place(rank, d),
                );
                (d, key)
            })
            .collect();
        // Ties keep the places they'd have with no order given, the
        // built-in order before a family left (#1973)
        chain.sort_by(|a, b| super::by_chain_key(a.1, b.1));
        chain
            .into_iter()
            .map(|(d, (order, _))| (d, order))
            .collect()
    }
}
