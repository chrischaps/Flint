//! The F3 "Terrain streaming" panel (#1990): how many of a streamed
//! range's tiles have their ground in, how many are on their way, and how
//! many scripts hold in, so a hold never released shows. The streamer
//! writes its [`StreamCounts`] into the run's resources each frame; the
//! panel reads them back. Made only for a scene with a terrain that says
//! `load_radius`.

use super::stream::StreamCounts;
use flint_package::egui;
use flint_package::panels::{DebugPanel, PanelCtx, PanelScene};

pub const TERRAIN_STREAMING_PANEL: &str = "Terrain streaming";

#[derive(Default)]
pub struct StreamPanel {
    open: bool,
    counts: StreamCounts,
}

impl DebugPanel for StreamPanel {
    fn name(&self) -> &str {
        TERRAIN_STREAMING_PANEL
    }

    fn weight(&self) -> u32 {
        8
    }

    fn sync(&mut self, ctx: &mut PanelCtx) {
        if let Some(counts) = ctx.resources.get::<StreamCounts>() {
            self.counts = *counts;
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let c = self.counts;
        egui::Grid::new("terrain_streaming")
            .num_columns(2)
            .striped(true)
            .show(ui, |ui| {
                ui.label("Tiles");
                ui.label(format!(
                    "{} · {} ground in · {} coming",
                    c.tiles, c.ground_in, c.coming
                ));
                ui.end_row();
                ui.label("Held");
                ui.label(match c.holds {
                    0 => "none".to_string(),
                    1 => format!("{} tiles by 1 hold", c.held),
                    n => format!("{} tiles by {n} holds", c.held),
                })
                .on_hover_text("terrain_hold: kept in whatever the camera does");
                ui.end_row();
            });
    }

    fn is_open(&self) -> bool {
        self.open
    }

    fn toggle(&mut self) {
        self.open = !self.open;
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

/// The panel when the scene has a terrain that streams, at the kernel's
/// `ScenePanels` point.
pub(super) fn for_scene(scene: &PanelScene) -> Option<Box<dyn DebugPanel>> {
    let streams = scene
        .world
        .entities_with_component(crate::components::TERRAIN)
        .iter()
        .any(|&id| crate::stream::streams(&scene.world.view(id, crate::components::TERRAIN)));
    streams.then(|| Box::new(StreamPanel::default()) as Box<dyn DebugPanel>)
}
