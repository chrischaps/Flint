//! The F3 "Physics" panel (#1770): the simulation's counts each frame, and
//! the switch for the `physics` debug view with its parts.
//!
//! The panel holds plain data. Its `sync` reads the run's
//! [`PhysicsSystem`](crate::PhysicsSystem) and whether the view is shown
//! (the kernel's `ShownViews`, which `--debug-mode physics` fills too),
//! and when a box was ticked writes the switch and the parts
//! ([`ViewParts`], a run resource the view reads) back.

use super::view::VIEW;
use crate::debug_view::{
    PhysicsStats, ViewParts, CONTACT, DYNAMIC, JOINT, KINEMATIC, SLEEPING, STATIC,
};
use flint_package::debug_view::ShownViews;
use flint_package::egui;
use flint_package::panels::{DebugPanel, PanelCtx};

pub const PHYSICS_DEBUG_PANEL: &str = "Physics";

pub struct PhysicsDebugPanel {
    open: bool,
    dirty: bool,
    pub stats: PhysicsStats,
    /// Whether the view is drawn
    pub drawing: bool,
    pub parts: ViewParts,
    /// Dynamic bodies held still over ground that isn't in (#1975), among
    /// the asleep and awake: `PhysicsSystem::held`
    held: usize,
}

impl Default for PhysicsDebugPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl PhysicsDebugPanel {
    pub fn new() -> Self {
        Self {
            open: false,
            dirty: false,
            stats: PhysicsStats::default(),
            drawing: false,
            parts: ViewParts::default(),
            held: 0,
        }
    }
}

/// A legend row: a short line in the colour, then what it means.
fn swatch(ui: &mut egui::Ui, color: [f32; 4], label: &str) {
    let [r, g, b, a] = color.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 10.0), egui::Sense::hover());
    ui.painter().line_segment(
        [rect.left_center(), rect.right_center()],
        egui::Stroke::new(2.5, egui::Color32::from_rgba_unmultiplied(r, g, b, a)),
    );
    ui.label(label);
}

impl DebugPanel for PhysicsDebugPanel {
    fn name(&self) -> &str {
        PHYSICS_DEBUG_PANEL
    }

    fn weight(&self) -> u32 {
        12
    }

    /// Write a ticked box back; otherwise mirror the counts and the switch.
    fn sync(&mut self, ctx: &mut PanelCtx) {
        if self.dirty {
            ctx.resources
                .get_or_insert_with(ShownViews::default)
                .set(VIEW, self.drawing);
            ctx.resources.insert(self.parts);
            self.dirty = false;
        }
        if let Some(physics) = crate::of(ctx.resources) {
            self.stats = physics.stats();
            self.held = physics.held().count();
        }
        self.drawing = ctx
            .resources
            .get::<ShownViews>()
            .is_some_and(|shown| shown.shows(VIEW));
        if let Some(parts) = ctx.resources.get::<ViewParts>() {
            self.parts = *parts;
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let s = self.stats;
        egui::Grid::new("physics_counts")
            .num_columns(2)
            .striped(true)
            .show(ui, |ui| {
                ui.label("Bodies");
                ui.label(format!(
                    "{} static · {} kinematic · {} dynamic",
                    s.static_bodies, s.kinematic_bodies, s.dynamic_bodies
                ));
                ui.end_row();
                ui.label("Dynamic");
                if self.held > 0 {
                    ui.label(format!(
                        "{} awake · {} asleep · {} held (no ground)",
                        s.awake, s.asleep, self.held
                    ));
                } else {
                    ui.label(format!("{} awake · {} asleep", s.awake, s.asleep));
                }
                ui.end_row();
                ui.label("Colliders");
                ui.label(format!("{} ({} sensors)", s.colliders, s.sensors));
                ui.end_row();
                ui.label("Joints");
                ui.label(s.joints.to_string());
                ui.end_row();
                ui.label("Contacts");
                ui.label(format!(
                    "{} pairs · {} points",
                    s.contact_pairs, s.contact_points
                ));
                ui.end_row();
                ui.label("Step");
                ui.label(match s.step_ms {
                    Some(ms) => format!("{ms:.3} ms (step {})", s.steps),
                    None => "not stepped yet".to_string(),
                });
                ui.end_row();
                ui.label("Gravity");
                let [x, y, z] = s.gravity;
                ui.label(format!("{x:.2}, {y:.2}, {z:.2} m/s²"));
                ui.end_row();
            });

        ui.separator();
        if ui
            .checkbox(&mut self.drawing, "Draw the physics view")
            .on_hover_text("--debug-mode physics from the command line")
            .changed()
        {
            self.dirty = true;
        }
        ui.add_enabled_ui(self.drawing, |ui| {
            ui.horizontal(|ui| {
                for (on, label) in [
                    (&mut self.parts.colliders, "colliders"),
                    (&mut self.parts.joints, "joints"),
                    (&mut self.parts.contacts, "contacts"),
                ] {
                    if ui.checkbox(on, label).changed() {
                        self.dirty = true;
                    }
                }
            });
            egui::Grid::new("physics_legend")
                .num_columns(4)
                .show(ui, |ui| {
                    swatch(ui, STATIC, "static");
                    swatch(ui, KINEMATIC, "kinematic");
                    ui.end_row();
                    swatch(ui, DYNAMIC, "dynamic");
                    swatch(ui, SLEEPING, "asleep");
                    ui.end_row();
                    swatch(ui, JOINT, "joint");
                    swatch(ui, CONTACT, "contact");
                    ui.end_row();
                });
            ui.weak("Sensors are dashed.");
        });
    }

    fn is_open(&self) -> bool {
        self.open
    }

    fn toggle(&mut self) {
        self.open = !self.open;
    }

    fn is_dirty(&self) -> bool {
        self.dirty
    }

    fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// The Physics panel when the scene has a body or a collider, at the
/// kernel's `ScenePanels` point.
pub(super) fn for_scene(scene: &flint_package::panels::PanelScene) -> Option<Box<dyn DebugPanel>> {
    let world = scene.world;
    use crate::components;
    let has_any = [components::RIGIDBODY, components::COLLIDER]
        .into_iter()
        .any(|c| !world.entities_with_component(c).is_empty());
    has_any.then(|| Box::new(PhysicsDebugPanel::new()) as Box<dyn DebugPanel>)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_draws_its_counts_and_legend() {
        let mut panel = PhysicsDebugPanel::new();
        panel.stats = PhysicsStats {
            static_bodies: 3,
            dynamic_bodies: 4,
            awake: 1,
            asleep: 3,
            step_ms: Some(0.25),
            steps: 12,
            ..Default::default()
        };
        panel.drawing = true;
        let ctx = egui::Context::default();
        #[allow(clippy::disallowed_methods)]
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| panel.ui(ui));
        output.textures_delta.clear();
        assert!(!panel.is_dirty(), "drawing ticks nothing");
    }
}
