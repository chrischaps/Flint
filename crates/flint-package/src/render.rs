//! The kernel's point for render features (ADR 0141 section 1, #1736): a
//! package's render half registers a **maker** here, never an instance, and
//! every host that builds a renderer (the player, `flint edit`, `flint
//! render` and its captures) makes the features from the list and hands
//! them to the renderer, in the launcher's package order, before its first
//! pipeline is built (`RendererConfig::features`). No host names a feature.
//!
//! A package registers once, on the player's [`Registry`](crate::Registry)
//! ([`Registry::render_feature`](crate::Registry::render_feature)); the
//! command line's [`Points`](crate::cli::Points) carry the same list (the
//! launcher copies it, as it copies the scene binders), and a CLI
//! extension may add one of its own there
//! ([`RenderFeatures::add_to`]). A host asks [`RenderFeatures::make`]; a
//! build with no render feature makes an empty list, which draws the
//! kernel's frame.
//!
//! The same list carries the run's **view composer** (ADR 0141 section 13,
//! #1739): at most one package's maker
//! ([`Registry::view_composer`](crate::Registry::view_composer), comic
//! panels'), which a host makes with [`RenderFeatures::composer`] into
//! `RendererConfig::composer`. None: every frame is one view.

use flint_render::feature::{FeatureCx, MakeFeature, RenderFeature};
use flint_render::view_composer::{MakeComposer, ViewComposer};

/// Every render feature's maker, with the package that registered it, in
/// the order they registered.
#[derive(Clone, Default)]
pub struct RenderFeatures {
    makers: Vec<(&'static str, MakeFeature)>,
    /// The view composer's maker, with its package: at most one.
    composer: Option<(&'static str, MakeComposer)>,
}

impl RenderFeatures {
    /// `package`'s maker, after those before it.
    pub fn add(&mut self, package: &'static str, make: MakeFeature) -> &mut Self {
        self.makers.push((package, make));
        self
    }

    /// `package`'s maker on the command line's points, after any there.
    pub fn add_to(points: &mut crate::cli::Points, package: &'static str, make: MakeFeature) {
        points
            .get_or_insert_default::<RenderFeatures>()
            .add(package, make);
    }

    /// One of each feature, made for `host` (`"player"`, `"render"`,
    /// `"edit"`): what a host hands `RendererConfig::features`.
    pub fn make(&self, host: &'static str) -> Vec<Box<dyn RenderFeature>> {
        let cx = FeatureCx { host };
        self.makers.iter().map(|(_, make)| make(&cx)).collect()
    }

    /// `package`'s view composer: one a run, so a second package's
    /// replaces the first's, with a warning.
    pub fn set_composer(&mut self, package: &'static str, make: MakeComposer) -> &mut Self {
        if let Some((before, _)) = self.composer {
            tracing::warn!(
                "two packages register a view composer: `{package}`'s replaces `{before}`'s"
            );
        }
        self.composer = Some((package, make));
        self
    }

    /// The view composer, made for `host`: what a host hands
    /// `RendererConfig::composer`. `None` when no package registered one.
    pub fn composer(&self, host: &'static str) -> Option<Box<dyn ViewComposer>> {
        let cx = FeatureCx { host };
        self.composer.map(|(_, make)| make(&cx))
    }

    /// The package whose view composer it is.
    pub fn composer_package(&self) -> Option<&'static str> {
        self.composer.map(|(package, _)| package)
    }

    /// The packages that registered one, in order.
    pub fn packages(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.makers.iter().map(|(package, _)| *package)
    }

    pub fn len(&self) -> usize {
        self.makers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.makers.is_empty()
    }

    /// The features the command line's `points` list, made for `host`:
    /// none when no package registered one.
    pub fn from_points(
        points: &crate::cli::Points,
        host: &'static str,
    ) -> Vec<Box<dyn RenderFeature>> {
        points
            .get::<RenderFeatures>()
            .map(|features| features.make(host))
            .unwrap_or_default()
    }

    /// The view composer the command line's `points` carry, made for
    /// `host`: none when no package registered one.
    pub fn composer_from_points(
        points: &crate::cli::Points,
        host: &'static str,
    ) -> Option<Box<dyn ViewComposer>> {
        points.get::<RenderFeatures>()?.composer(host)
    }
}

impl std::fmt::Debug for RenderFeatures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.packages()).finish()
    }
}
