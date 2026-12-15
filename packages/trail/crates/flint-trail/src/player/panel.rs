//! The F3 Trails panel (#2345): what the scene's ribbons hold, read from
//! the [`TrailReadout`] the subsystem leaves in the run's resources each
//! feed. Made at the kernel's `ScenePanels` point for a scene with a
//! `trail`, so a run without the debug HUD has none.

use super::TrailReadout;
use flint_package::panels::{DebugPanel, PanelCtx, PanelScene};

/// The panel for a scene with a trail.
pub(super) fn for_scene(scene: &PanelScene) -> Option<Box<dyn DebugPanel>> {
    (!scene.world.entities_with_component(crate::TRAIL).is_empty())
        .then(|| Box::<TrailPanel>::default() as Box<dyn DebugPanel>)
}

#[derive(Default)]
struct TrailPanel {
    open: bool,
    shown: TrailReadout,
}

/// Bytes in the unit a reader takes in at a glance.
fn bytes(n: usize) -> String {
    match n {
        n if n >= 1 << 20 => format!("{:.1} MB", n as f64 / (1 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.1} KB", n as f64 / (1 << 10) as f64),
        n => format!("{n} B"),
    }
}

impl TrailPanel {
    /// The panel's lines, as `ui` draws them.
    fn lines(&self) -> Vec<String> {
        let r = &self.shown;
        let mut lines = vec![
            format!("{} ribbons, {} strips", r.strands, r.draws),
            format!("{} points held", r.points),
            format!("arena {}", bytes(r.arena_bytes)),
        ];
        if !r.capped.is_empty() {
            lines.push(format!(
                "at max_points, dropping their oldest: {}",
                r.capped.join(", ")
            ));
        }
        lines
    }
}

impl DebugPanel for TrailPanel {
    fn name(&self) -> &str {
        "Trails"
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        for line in self.lines() {
            ui.label(line);
        }
    }

    fn is_open(&self) -> bool {
        self.open
    }

    fn toggle(&mut self) {
        self.open = !self.open;
    }

    fn sync(&mut self, ctx: &mut PanelCtx) {
        if let Some(r) = ctx.resources.get::<TrailReadout>() {
            if *r != self.shown {
                self.shown = r.clone();
            }
        }
    }

    fn is_dirty(&self) -> bool {
        false
    }

    fn clear_dirty(&mut self) {}

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_says_what_the_ribbons_hold_and_which_are_capped() {
        let mut panel = TrailPanel {
            open: false,
            shown: TrailReadout {
                strands: 3,
                points: 48_000,
                draws: 12,
                arena_bytes: 3 << 20,
                capped: vec!["thread".into()],
            },
        };
        assert_eq!(
            panel.lines(),
            [
                "3 ribbons, 12 strips",
                "48000 points held",
                "arena 3.0 MB",
                "at max_points, dropping their oldest: thread",
            ]
        );
        panel.shown.capped.clear();
        assert_eq!(panel.lines().len(), 3, "no cap line while none is capped");
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(2048), "2.0 KB");
    }
}
