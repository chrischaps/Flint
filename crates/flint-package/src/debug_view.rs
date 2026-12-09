//! A package's debug views (#1770): what it draws over the frame as lines
//! to show what the frame alone hides, under a name `--debug-mode` takes
//! beside the renderer's shading modes. The physics package's `physics`
//! view (every collider, joint and contact) is the first.
//!
//! A package registers a [`DebugView`] once a run
//! ([`Registry::debug_view`](crate::Registry::debug_view)), which lands in
//! the registry's [`DebugViews`] point. Two hosts draw them:
//!
//! - **the player** (`flint play`, `flint-player`): `--debug-mode <view>`
//!   puts the name in the run's [`ShownViews`] resource, which a package's
//!   panel may toggle too, and each frame every shown view adds its lines
//!   to the frame's world lines, with `live` set: the run's resources hold
//!   the package's live state.
//! - **a capture** (`flint render --debug-mode <view>`): no game runs, so
//!   the view is lent a scratch set of resources (every package's run
//!   resources, then the scene reads, both before the models load) and the
//!   scene's model search, and makes what it shows from the world as
//!   authored.
//!
//! No host names a view: they ask [`choose`] what a `--debug-mode` word
//! means and walk the point.

use flint_core::world_line::WorldLine;
use flint_ecs::FlintWorld;
use flint_render::model_loader::ModelLoadConfig;
use flint_render::DebugMode;
use std::collections::BTreeSet;

/// What a view is lent each time it draws.
pub struct ViewCx<'a> {
    /// The world as this frame has it (the player's), or as authored with
    /// its models loaded (a capture's).
    pub world: &'a mut FlintWorld,
    /// The run's resources (the player's), or a scratch set a capture made
    /// for the view: every package's run resources and scene reads.
    pub resources: &'a mut crate::Resources,
    /// Whether a game is running in `resources`. A capture's view makes
    /// its own state from the world.
    pub live: bool,
    /// The scene's model search, in a capture: what a view reads a file
    /// through (a mesh collider's triangles). `None` in the player.
    pub models: Option<&'a ModelLoadConfig>,
    /// Where the frame is seen from: the player's camera, or the capture's.
    pub eye: ViewEye,
    /// Where the lines go: the frame's world lines (ADR 0083), drawn with a
    /// depth test over the finished image.
    pub out: &'a mut Vec<WorldLine>,
}

/// A frame's camera, as a view is lent it (#2076: the audio view's marks
/// keep their size on screen, and a capture's camera is its listener).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewEye {
    pub position: [f32; 3],
    pub forward: [f32; 3],
}

/// Draws a view's lines into `cx.out`, and says in a line what it drew
/// (`flint render` prints it), or `None`.
pub type DrawView = fn(&mut ViewCx) -> Option<String>;

/// One package's view.
#[derive(Clone, Copy)]
pub struct DebugView {
    /// The package that registered it.
    pub package: &'static str,
    /// What `--debug-mode` calls it.
    pub name: &'static str,
    /// What it shows, for the flag's error and help.
    pub does: &'static str,
    pub draw: DrawView,
}

impl std::fmt::Debug for DebugView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DebugView")
            .field("package", &self.package)
            .field("name", &self.name)
            .finish()
    }
}

/// Every package's view, in registration order: a registry point.
#[derive(Debug, Default, Clone)]
pub struct DebugViews(pub Vec<DebugView>);

impl DebugViews {
    /// The view `--debug-mode <name>` names.
    pub fn named(&self, name: &str) -> Option<&DebugView> {
        self.0.iter().find(|v| v.name == name)
    }
}

/// The views the player draws this frame, by name: a run resource the
/// player fills from `--debug-mode` and a package's panel toggles.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ShownViews(pub BTreeSet<&'static str>);

impl ShownViews {
    pub fn shows(&self, name: &str) -> bool {
        self.0.contains(name)
    }

    /// Show `name` or stop showing it.
    pub fn set(&mut self, name: &'static str, on: bool) {
        if on {
            self.0.insert(name);
        } else {
            self.0.remove(name);
        }
    }
}

/// What a `--debug-mode` word means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugChoice {
    /// One of the renderer's shading modes ([`DebugMode::NAMES`]).
    Shading(DebugMode),
    /// A package's view, by its name.
    View(&'static str),
}

impl DebugChoice {
    /// The word as `--debug-mode` takes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Shading(mode) => mode.name(),
            Self::View(name) => name,
        }
    }
}

/// The shading mode or view `name` is, or an error listing every name this
/// run takes: the renderer's modes, then each view with its package.
pub fn choose(name: &str, views: Option<&DebugViews>) -> Result<DebugChoice, String> {
    if let Some(mode) = DebugMode::named(name) {
        return Ok(DebugChoice::Shading(mode));
    }
    if let Some(view) = views.and_then(|v| v.named(name)) {
        return Ok(DebugChoice::View(view.name));
    }
    let mut names: Vec<String> = DebugMode::NAMES
        .iter()
        .map(|(n, _)| (*n).to_string())
        .collect();
    for view in views.map(|v| v.0.as_slice()).unwrap_or_default() {
        names.push(format!(
            "{} (the {} package: {})",
            view.name, view.package, view.does
        ));
    }
    Err(format!(
        "unknown debug mode '{name}'; valid values: {}",
        names.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nothing(_: &mut ViewCx) -> Option<String> {
        None
    }

    fn views() -> DebugViews {
        DebugViews(vec![DebugView {
            package: "toy",
            name: "springs",
            does: "each spring as a line",
            draw: nothing,
        }])
    }

    #[test]
    fn a_word_is_a_shading_mode_first_then_a_view() {
        assert_eq!(
            choose("wireframe", Some(&views())),
            Ok(DebugChoice::Shading(DebugMode::WireframeOnly))
        );
        assert_eq!(
            choose("springs", Some(&views())),
            Ok(DebugChoice::View("springs"))
        );
        assert_eq!(choose("springs", Some(&views())).unwrap().name(), "springs");
        assert_eq!(choose("depth", None).unwrap().name(), "depth");
    }

    #[test]
    fn an_unknown_word_lists_the_modes_and_each_view_with_its_package() {
        let err = choose("sparkles", Some(&views())).unwrap_err();
        assert!(err.starts_with("unknown debug mode 'sparkles'"), "{err}");
        assert!(err.contains("wireframe-overlay"), "{err}");
        assert!(
            err.contains("springs (the toy package: each spring as a line)"),
            "{err}"
        );
        // Without the view's package, the word is unknown
        assert!(choose("springs", None).is_err());
    }

    #[test]
    fn shown_views_toggle_by_name() {
        let mut shown = ShownViews::default();
        assert!(!shown.shows("springs"));
        shown.set("springs", true);
        assert!(shown.shows("springs"));
        shown.set("springs", false);
        assert_eq!(shown, ShownViews::default());
    }
}
