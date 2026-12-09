//! The package debug views a run shows (#1770, #1859): the run resource
//! `--debug-mode <view>`, a package's panel and a script's
//! `show_debug_view` all write, and the player reads each frame to draw
//! the views it names. Here, below both, so a script function can read it
//! (`debug_view_shown`); the views themselves are
//! `flint_package::debug_view`'s.

use std::collections::BTreeSet;

/// The views the player draws this frame, by name: a run resource the
/// player fills from `--debug-mode`, a package's panel toggles and a
/// script's `show_debug_view` sets.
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

/// A registered view as a script names it: what `show_debug_view` accepts,
/// and what its error lists for a name that is none of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewName {
    /// What `--debug-mode` and `show_debug_view` call it: `physics`.
    pub name: &'static str,
    /// The package that registered it.
    pub package: &'static str,
    /// What it shows, in a few words.
    pub does: &'static str,
}

impl ViewName {
    /// `physics (the physics package: ...)`, as `--debug-mode`'s error
    /// lists a view.
    pub fn described(&self) -> String {
        format!(
            "{} (the {} package: {})",
            self.name, self.package, self.does
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
