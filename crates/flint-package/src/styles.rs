//! The kernel's point for styles (ADR 0143 decision 5, #1915): a style
//! package registers each of its styles' descriptors
//! ([`Registry::style`](crate::Registry::style)) and its looks
//! ([`Registry::look`](crate::Registry::look)), and every host puts the
//! package list's styles under its base `StyleRegistry` before a scene is
//! bound: the player's run, the command line's points (copied from the
//! player's registry, as the scene binders are), the scene viewer and
//! `flint render`'s still and stage. `SceneBinding::over(scope, &base)`
//! then lays a scene's user styles over that base.
//!
//! A style package has no render feature and no subsystem: a style is a
//! value the kernel's style frame draws, and its F4 rows are the kernel's
//! descriptor-driven Styles section. Its place in a stage's chain is its
//! descriptor's `default_order` (the index it had as a built-in), so the
//! order packages register in moves no chain.
//!
//! A package may register a style source too
//! ([`Registry::style_source`](crate::Registry::style_source), #1929): what
//! loads a scene's style files (the `user-styles` package's
//! `.shader.toml`s). The base registry holds it, so every registry a scene
//! is bound with asks it; a project whose `[packages]` leaves its package
//! out hears, where a scene keeps such a file, which package it needs.

use flint_core::package::InUse;
use flint_render::stylize::{StyleDescriptor, StyleRegistry, StyleSource};

/// Every style and look the listed packages registered, each with its
/// package, in the order they registered.
#[derive(Clone, Default)]
pub struct PackageStyles {
    styles: Vec<(&'static str, &'static StyleDescriptor)>,
    looks: Vec<(&'static str, &'static str, &'static str)>,
    sources: Vec<(&'static str, &'static dyn StyleSource)>,
}

impl PackageStyles {
    /// `package`'s style, after those before it.
    pub fn add(&mut self, package: &'static str, style: &'static StyleDescriptor) -> &mut Self {
        self.styles.push((package, style));
        self
    }

    /// `package`'s look `name` (a `.look.toml`'s text), after those before it.
    pub fn add_look(
        &mut self,
        package: &'static str,
        name: &'static str,
        text: &'static str,
    ) -> &mut Self {
        self.looks.push((package, name, text));
        self
    }

    /// `package`'s style source (#1929), after those before it.
    pub fn add_source(
        &mut self,
        package: &'static str,
        source: &'static dyn StyleSource,
    ) -> &mut Self {
        self.sources.push((package, source));
        self
    }

    /// Each style with its package, in registration order.
    pub fn styles(&self) -> impl Iterator<Item = (&'static str, &'static StyleDescriptor)> + '_ {
        self.styles.iter().copied()
    }

    /// The packages that registered a style, each once, in order.
    pub fn packages(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        let packages = self.styles.iter().map(|(p, _)| p);
        for package in packages.chain(self.sources.iter().map(|(p, _)| p)) {
            if !out.contains(package) {
                out.push(package);
            }
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.styles.is_empty() && self.looks.is_empty() && self.sources.is_empty()
    }

    /// The styles of the packages `packages` lets in (`None`: every one)
    /// registered into `styles`, after what it holds, each as its
    /// package's. A refusal (a name or component already taken) is a
    /// warning naming the package; the rest still register. (Their looks
    /// are left out of a project's look search by its host, which knows the
    /// project: `flint_render::look::leave_out_package_looks`, #2017.)
    pub fn install(&self, styles: &mut StyleRegistry, packages: Option<&InUse>) {
        for (package, style) in &self.styles {
            if packages.is_some_and(|in_use| !in_use.is_on(package)) {
                // Said where a scene names it, rather than as unknown
                styles.note_missing(
                    style.name,
                    package,
                    "[packages] in flint.toml leaves it out",
                );
                continue;
            }
            if let Err(e) = styles.register_from(package, style) {
                tracing::warn!("package {package}'s style: {e}");
            }
        }
        for (package, source) in &self.sources {
            if packages.is_some_and(|in_use| !in_use.is_on(package)) {
                // A scene's style file is told which package reads it
                styles.note_missing_source(package, "[packages] in flint.toml leaves it out");
                continue;
            }
            styles.add_source(*source);
        }
    }

    /// The base registry a host draws with: the kernel's styles, then the
    /// packages' that `packages` lets in.
    pub fn base(&self, packages: Option<&InUse>) -> StyleRegistry {
        let mut styles = StyleRegistry::new();
        self.install(&mut styles, packages);
        styles
    }

    /// Hand the packages' looks to the look search (`flint_render::look`),
    /// once a run: a look is found by name as a compiled-in one is.
    pub fn install_looks(&self) {
        for (package, name, text) in &self.looks {
            flint_render::look::add_package_look(package, name, text);
        }
    }

    /// The run's package styles on the command line's points: the
    /// launcher's (copied from the player's registry), else none.
    pub fn of_points(points: &crate::cli::Points) -> PackageStyles {
        points.get::<PackageStyles>().cloned().unwrap_or_default()
    }
}

impl std::fmt::Debug for PackageStyles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PackageStyles")
            .field(
                "styles",
                &self
                    .styles
                    .iter()
                    .map(|(p, d)| format!("{p}:{}", d.name))
                    .collect::<Vec<_>>(),
            )
            .field(
                "looks",
                &self
                    .looks
                    .iter()
                    .map(|(p, n, _)| format!("{p}:{n}"))
                    .collect::<Vec<_>>(),
            )
            .field(
                "sources",
                &self.sources.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
            )
            .finish()
    }
}
