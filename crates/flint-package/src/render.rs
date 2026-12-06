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
//!
//! **Only the packages a project lets in** (#1801): every maker takes the
//! scene's project's [`InUse`] (its `[packages]`, `None` without one) and
//! makes nothing of a package it leaves out, as the scene binders
//! (`bind_with`) and the subsystems (`leaves_out`) do. A host that changes
//! projects between scenes (the player's transition) asks
//! [`made_for`](RenderFeatures::made_for) whether its renderer's set still
//! fits, and hands the renderer a new one when it doesn't
//! (`SceneRenderer::set_features`).

use flint_core::package::InUse;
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

    /// One of each feature of a package `packages` lets in (`None`: every
    /// one), made for `host` (`"player"`, `"render"`, `"edit"`): what a
    /// host hands `RendererConfig::features`.
    pub fn make(
        &self,
        host: &'static str,
        packages: Option<&InUse>,
    ) -> Vec<Box<dyn RenderFeature>> {
        let cx = FeatureCx { host };
        self.makers_in(packages).map(|make| make(&cx)).collect()
    }

    /// The makers of the packages `packages` lets in, in order.
    fn makers_in<'a>(
        &'a self,
        packages: Option<&'a InUse>,
    ) -> impl Iterator<Item = MakeFeature> + 'a {
        self.makers
            .iter()
            .filter(move |(package, _)| lets_in(packages, package))
            .map(|(_, make)| *make)
    }

    /// Which of the run's features and composer `packages` lets in: what a
    /// renderer made with [`make`](Self::make) and
    /// [`composer`](Self::composer) holds. Two scenes whose sets are equal
    /// draw with the same renderer; a host that moves between them
    /// compares these (#1801).
    pub fn made_for(&self, packages: Option<&InUse>) -> Made {
        Made {
            features: self
                .makers
                .iter()
                .map(|(package, _)| lets_in(packages, package))
                .collect(),
            composer: self
                .composer
                .is_some_and(|(package, _)| lets_in(packages, package)),
        }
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
    /// `RendererConfig::composer`. `None` when no package registered one,
    /// or `packages` leaves its package out.
    pub fn composer(
        &self,
        host: &'static str,
        packages: Option<&InUse>,
    ) -> Option<Box<dyn ViewComposer>> {
        let cx = FeatureCx { host };
        self.composer
            .filter(|(package, _)| lets_in(packages, package))
            .map(|(_, make)| make(&cx))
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

    /// The features the command line's `points` list of the packages
    /// `packages` lets in, made for `host`: none when no package registered
    /// one.
    pub fn from_points(
        points: &crate::cli::Points,
        host: &'static str,
        packages: Option<&InUse>,
    ) -> Vec<Box<dyn RenderFeature>> {
        points
            .get::<RenderFeatures>()
            .map(|features| features.make(host, packages))
            .unwrap_or_default()
    }

    /// A host's `own` features (the ones an editor's package names for its
    /// own view: the particle editor's particles, #1738), then each of the
    /// run's (`points`, made for `host`) that none of its own shares a name
    /// with (#1785). The run's list holds the editor's package too, so a
    /// feature isn't made twice, and its own still draws with no launcher.
    /// Of the run's, only those of a package `packages` lets in (#1801); an
    /// editor's own are its own to draw.
    pub fn with_own(
        points: &crate::cli::Points,
        host: &'static str,
        own: Vec<Box<dyn RenderFeature>>,
        packages: Option<&InUse>,
    ) -> Vec<Box<dyn RenderFeature>> {
        let mut features = own;
        let Some(run) = points.get::<RenderFeatures>() else {
            return features;
        };
        let cx = FeatureCx { host };
        for make in run.makers_in(packages) {
            let feature = make(&cx);
            if features.iter().all(|f| f.name() != feature.name()) {
                features.push(feature);
            }
        }
        features
    }

    /// The view composer the command line's `points` carry, made for
    /// `host`: none when no package registered one, or `packages` leaves
    /// its package out.
    pub fn composer_from_points(
        points: &crate::cli::Points,
        host: &'static str,
        packages: Option<&InUse>,
    ) -> Option<Box<dyn ViewComposer>> {
        points.get::<RenderFeatures>()?.composer(host, packages)
    }
}

/// Whether `packages` lets `package` in: every package without a
/// `[packages]` table, and one the manifests don't know (#1678).
fn lets_in(packages: Option<&InUse>, package: &str) -> bool {
    packages.is_none_or(|in_use| in_use.is_on(package))
}

/// Which of the run's render features, and whether its view composer, a
/// renderer made for one project's packages holds
/// ([`RenderFeatures::made_for`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Made {
    /// One a registered feature, in order: made or not.
    pub features: Vec<bool>,
    /// Whether the composer was made.
    pub composer: bool,
}

impl std::fmt::Debug for RenderFeatures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.packages()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flint_render::feature_swatch::swatch;

    fn names(features: &[Box<dyn RenderFeature>]) -> Vec<&'static str> {
        features.iter().map(|f| f.name()).collect()
    }

    /// A host's own feature is made once, before the run's, and the run's
    /// reach a host that names none (#1785).
    #[test]
    fn a_hosts_own_features_go_first_and_the_runs_follow_once() {
        let mut points = crate::cli::Points::new();
        assert!(RenderFeatures::with_own(&points, "edit", Vec::new(), None).is_empty());
        assert_eq!(
            names(&RenderFeatures::with_own(
                &points,
                "edit",
                vec![swatch(&FeatureCx { host: "edit" })],
                None
            )),
            ["swatch"],
            "a host's own draw with no launcher"
        );
        RenderFeatures::add_to(&mut points, "swatch", swatch);
        assert_eq!(
            names(&RenderFeatures::with_own(&points, "edit", Vec::new(), None)),
            ["swatch"]
        );
        let own = vec![swatch(&FeatureCx { host: "preview" })];
        assert_eq!(
            names(&RenderFeatures::with_own(&points, "edit", own, None)),
            ["swatch"],
            "the run's of the same name is left to the host's own"
        );
    }

    fn leaving_out(package: &str) -> InUse {
        InUse {
            manifest: "flint.toml".into(),
            on: ["engine".to_string()].into(),
            left_out: vec![flint_core::package::parse(
                &format!(
                    "[package]\nname = \"{package}\"\nversion = \"0.1.0\"\n\
                     tier = \"standard\"\nsummary = \"s\"\nengine = \"^0.1\"\n"
                ),
                format!("packages/{package}/package.toml").as_ref(),
            )
            .unwrap()],
            off: [package.to_string()].into(),
        }
    }

    fn one_view(_: &FeatureCx) -> Box<dyn ViewComposer> {
        unreachable!("a left-out composer is never made")
    }

    /// A package `[packages]` leaves out has no feature and no composer
    /// made (#1801), in every maker; one the manifests don't know is in.
    #[test]
    fn a_left_out_package_makes_no_feature_and_no_composer() {
        let mut run = RenderFeatures::default();
        run.add("swatch", swatch);
        run.set_composer("pages", one_view);
        let no_swatch = leaving_out("swatch");
        let no_pages = leaving_out("pages");
        assert_eq!(names(&run.make("render", None)), ["swatch"]);
        assert!(run.make("render", Some(&no_swatch)).is_empty());
        assert_eq!(names(&run.make("render", Some(&no_pages))), ["swatch"]);
        assert!(run.composer("render", Some(&no_pages)).is_none());

        assert_eq!(
            run.made_for(None),
            Made {
                features: vec![true],
                composer: true
            }
        );
        assert_eq!(run.made_for(Some(&no_swatch)).features, [false]);
        assert!(!run.made_for(Some(&no_pages)).composer);
        assert_eq!(run.made_for(Some(&no_pages)).features, [true]);

        let mut points = crate::cli::Points::new();
        points.insert(run.clone());
        assert!(RenderFeatures::from_points(&points, "render", Some(&no_swatch)).is_empty());
        assert!(RenderFeatures::composer_from_points(&points, "render", Some(&no_pages)).is_none());
        let own = vec![swatch(&FeatureCx { host: "edit" })];
        assert_eq!(
            names(&RenderFeatures::with_own(
                &points,
                "edit",
                own,
                Some(&no_swatch)
            )),
            ["swatch"],
            "an editor's own feature is its own to draw"
        );
        assert!(RenderFeatures::with_own(&points, "edit", Vec::new(), Some(&no_swatch)).is_empty());
    }
}
