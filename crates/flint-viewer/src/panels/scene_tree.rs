//! Hierarchical scene tree panel showing all entities
//!
//! A row drags onto another to become its child, or onto the "no parent"
//! strip under the tree to become a root (#1360). The tree only asks: what
//! [`SceneTree::ui`] returns is a [`Reparent`], which the viewer makes a
//! field edit, so the save writes it and undo takes it back. A drop that
//! would make an entity its own ancestor is refused here and by the world.

use std::collections::HashSet;

use flint_core::EntityId;
use flint_ecs::FlintWorld;

/// An entry in the scene tree
struct TreeEntry {
    id: EntityId,
    name: String,
    archetype: String,
    parent_id: Option<EntityId>,
}

/// A row being dragged: the payload egui's drag-and-drop carries.
#[derive(Clone, Copy, Debug)]
struct Dragged(EntityId);

/// A drop the tree asks for: `child` under `parent`, `None` a root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reparent {
    pub child: EntityId,
    pub parent: Option<EntityId>,
}

/// Scene tree panel — shows entities as a collapsible hierarchy
#[derive(Default)]
pub struct SceneTree {
    entries: Vec<TreeEntry>,
    selected: Option<EntityId>,
    filter_text: String,
    /// What a drop this frame asked for
    dropped: Option<Reparent>,
}

impl SceneTree {
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuild the tree from the current world state
    pub fn update(&mut self, world: &FlintWorld) {
        self.entries.clear();

        for entity in world.all_entities() {
            self.entries.push(TreeEntry {
                id: entity.id,
                name: entity.name.clone(),
                archetype: entity
                    .archetype
                    .clone()
                    .unwrap_or_else(|| "unknown".to_string()),
                parent_id: world.get_parent(entity.id),
            });
        }

        // Sort by name for consistent ordering within each level
        self.entries.sort_by(|a, b| a.name.cmp(&b.name));
    }

    /// Get the currently selected entity
    pub fn selected_entity(&self) -> Option<EntityId> {
        self.selected
    }

    /// Programmatically select an entity (e.g. from viewport picking)
    pub fn select(&mut self, entity_id: Option<EntityId>) {
        self.selected = entity_id;
    }

    fn entry(&self, id: EntityId) -> Option<&TreeEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Whether `child` may be put under `parent` (`None`: made a root): a
    /// change, and no cycle, so not under itself or one of its descendants.
    pub fn can_reparent(&self, child: EntityId, parent: Option<EntityId>) -> bool {
        let Some(entry) = self.entry(child) else {
            return false;
        };
        if entry.parent_id == parent {
            return false;
        }
        // Walk up from the new parent: reaching the child is a cycle. The
        // walk is capped at the tree's size, so a bad chain still ends
        let mut at = parent;
        for _ in 0..=self.entries.len() {
            match at {
                None => return true,
                Some(id) if id == child => return false,
                Some(id) => at = self.entry(id).and_then(|e| e.parent_id),
            }
        }
        false
    }

    /// Find root entries (no parent)
    fn roots(&self) -> Vec<&TreeEntry> {
        self.entries
            .iter()
            .filter(|e| e.parent_id.is_none())
            .collect()
    }

    /// Find children of a given entity
    fn children_of(&self, parent_id: EntityId) -> Vec<&TreeEntry> {
        self.entries
            .iter()
            .filter(|e| e.parent_id == Some(parent_id))
            .collect()
    }

    /// Build the set of entity IDs visible when a filter is active.
    /// Includes matching entities and all their ancestors.
    fn build_visible_set(&self, filter: &str) -> HashSet<EntityId> {
        let mut visible = HashSet::new();

        for entry in &self.entries {
            if entry.name.to_lowercase().contains(filter)
                || entry.archetype.to_lowercase().contains(filter)
            {
                // Add the matching entity
                visible.insert(entry.id);
                // Walk up the parent chain to make ancestors visible
                let mut current_id = entry.parent_id;
                while let Some(pid) = current_id {
                    if !visible.insert(pid) {
                        break; // Already visited this ancestor
                    }
                    current_id = self
                        .entries
                        .iter()
                        .find(|e| e.id == pid)
                        .and_then(|e| e.parent_id);
                }
            }
        }

        visible
    }

    /// Draw the scene tree UI. A row dropped somewhere it may go is the
    /// [`Reparent`] returned, for the viewer to make an edit of.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<Reparent> {
        self.dropped = None;
        ui.heading("Scene Tree");
        ui.separator();

        // Search filter
        ui.horizontal(|ui| {
            ui.label("\u{1F50D}");
            ui.text_edit_singleline(&mut self.filter_text);
            if !self.filter_text.is_empty() && ui.small_button("\u{2715}").clicked() {
                self.filter_text.clear();
            }
        });
        ui.separator();

        let filter = self.filter_text.to_lowercase();
        let filtering = !filter.is_empty();

        // Build visible set when filtering
        let visible_set = if filtering {
            Some(self.build_visible_set(&filter))
        } else {
            None
        };

        // Count visible entities
        let visible_count = if let Some(ref vs) = visible_set {
            vs.len()
        } else {
            self.entries.len()
        };

        ui.label(format!(
            "{} / {} entities",
            visible_count,
            self.entries.len()
        ));
        ui.separator();

        // Collect data needed for rendering (avoids borrow issues with &mut self)
        let roots: Vec<(EntityId, String, String)> = self
            .roots()
            .iter()
            .filter(|e| visible_set.as_ref().is_none_or(|vs| vs.contains(&e.id)))
            .map(|e| (e.id, e.name.clone(), e.archetype.clone()))
            .collect();

        // While a row is dragged, a strip under the tree makes it a root;
        // the rows keep their places, the list just stops short of it
        let dragging = egui::DragAndDrop::payload::<Dragged>(ui.ctx()).map(|d| d.0);
        const STRIP: f32 = 30.0;
        let mut scroll = egui::ScrollArea::vertical();
        if dragging.is_some() {
            scroll = scroll.max_height((ui.available_height() - STRIP - 6.0).max(STRIP));
        }
        scroll.show(ui, |ui| {
            for (id, name, archetype) in &roots {
                self.render_node(ui, *id, name, archetype, &visible_set, filtering);
            }
        });

        if let Some(child) = dragging {
            ui.add_space(4.0);
            self.root_strip(ui, child, STRIP);
            self.paint_dragged(ui, child);
        }

        self.dropped.take()
    }

    /// The strip that makes the dragged entity a root, under the tree.
    /// The strip is drawn `height` high, but the drop zone is all the panel
    /// under the tree, so a drop anywhere below the rows is a root.
    fn root_strip(&mut self, ui: &mut egui::Ui, child: EntityId, height: f32) {
        let ok = self.can_reparent(child, None);
        let (zone, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), ui.available_height().max(height)),
            egui::Sense::hover(),
        );
        let rect = egui::Rect::from_min_size(zone.min, egui::vec2(zone.width(), height));
        let over = response.dnd_hover_payload::<Dragged>().is_some();
        let visuals = ui.visuals();
        let colour = if !ok {
            visuals.weak_text_color().gamma_multiply(0.5)
        } else if over {
            visuals.selection.stroke.color
        } else {
            visuals.weak_text_color()
        };
        if over && ok {
            ui.painter()
                .rect_filled(rect, 4.0, visuals.selection.bg_fill.gamma_multiply(0.35));
        }
        ui.painter().rect_stroke(
            rect,
            4.0,
            egui::Stroke::new(1.0f32, colour),
            egui::StrokeKind::Inside,
        );
        let text = if ok {
            "Drop here: no parent"
        } else {
            "Already at the top"
        };
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(12.0),
            colour,
        );
        if response.dnd_release_payload::<Dragged>().is_some() && ok {
            self.dropped = Some(Reparent {
                child,
                parent: None,
            });
        }
    }

    /// The dragged row's name, riding with the pointer.
    fn paint_dragged(&self, ui: &egui::Ui, child: EntityId) {
        let (Some(p), Some(entry)) = (ui.ctx().pointer_latest_pos(), self.entry(child)) else {
            return;
        };
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::new("scene_tree_drag"),
        ));
        let visuals = ui.visuals();
        let galley = painter.layout_no_wrap(
            entry.name.clone(),
            egui::FontId::proportional(13.0),
            visuals.strong_text_color(),
        );
        // Below and right of the pointer, clear of the row it points at
        let at = p + egui::vec2(18.0, 16.0);
        let back = egui::Rect::from_min_size(at, galley.size()).expand2(egui::vec2(6.0, 3.0));
        painter.rect_filled(back, 4.0, visuals.window_fill.gamma_multiply(0.92));
        painter.rect_stroke(back, 4.0, visuals.window_stroke, egui::StrokeKind::Outside);
        painter.galley(at, galley, visuals.strong_text_color());
    }

    /// A row is a drag source and a drop target: dropped on, the dragged
    /// entity is asked to become this one's child. A row it may go to is
    /// filled and outlined in the selection colour as it passes over; one it
    /// may not (below itself, its parent already) is struck through faintly.
    fn drag_and_drop(&mut self, ui: &egui::Ui, response: &egui::Response, id: EntityId) {
        response.dnd_set_drag_payload(Dragged(id));
        if let Some(dragged) = response.dnd_hover_payload::<Dragged>() {
            let ok = self.can_reparent(dragged.0, Some(id));
            let rect = response.rect.expand(1.0);
            let visuals = ui.visuals();
            if ok {
                ui.painter()
                    .rect_filled(rect, 3.0, visuals.selection.bg_fill.gamma_multiply(0.35));
                ui.painter().rect_stroke(
                    rect,
                    3.0,
                    egui::Stroke::new(1.5f32, visuals.selection.stroke.color),
                    egui::StrokeKind::Outside,
                );
            } else if dragged.0 != id {
                let y = rect.center().y;
                ui.painter().line_segment(
                    [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                    egui::Stroke::new(1.0f32, visuals.weak_text_color().gamma_multiply(0.6)),
                );
            }
        }
        if let Some(dragged) = response.dnd_release_payload::<Dragged>() {
            if self.can_reparent(dragged.0, Some(id)) {
                self.dropped = Some(Reparent {
                    child: dragged.0,
                    parent: Some(id),
                });
            }
        }
    }

    /// Recursively render a tree node
    fn render_node(
        &mut self,
        ui: &mut egui::Ui,
        id: EntityId,
        name: &str,
        archetype: &str,
        visible_set: &Option<HashSet<EntityId>>,
        filtering: bool,
    ) {
        let children: Vec<(EntityId, String, String)> = self
            .children_of(id)
            .iter()
            .filter(|e| visible_set.as_ref().is_none_or(|vs| vs.contains(&e.id)))
            .map(|e| (e.id, e.name.clone(), e.archetype.clone()))
            .collect();

        let is_selected = self.selected == Some(id);
        let label = format!("{} ({})", name, archetype);

        if children.is_empty() {
            // Leaf node — render with indent to align with disclosure triangles
            ui.horizontal(|ui| {
                ui.add_space(18.0); // Match CollapsingHeader triangle width
                let response = ui
                    .selectable_label(is_selected, &label)
                    .interact(egui::Sense::drag());
                if response.clicked() {
                    self.selected = Some(id);
                }
                self.drag_and_drop(ui, &response, id);
            });
        } else {
            // Branch node — CollapsingHeader with children
            let default_open = true; // Always open by default
            let header_response =
                egui::CollapsingHeader::new(egui::RichText::new(&label).color(if is_selected {
                    ui.visuals().selection.stroke.color
                } else {
                    ui.visuals().text_color()
                }))
                .id_salt(id.0)
                .default_open(default_open)
                .open(if filtering { Some(true) } else { None }) // Force open when filtering
                .show(ui, |ui| {
                    for (child_id, child_name, child_archetype) in &children {
                        self.render_node(
                            ui,
                            *child_id,
                            child_name,
                            child_archetype,
                            visible_set,
                            filtering,
                        );
                    }
                });

            // Select on header click
            let header = header_response
                .header_response
                .interact(egui::Sense::drag());
            if header.clicked() {
                self.selected = Some(id);
            }
            self.drag_and_drop(ui, &header, id);

            // Draw selection highlight on header if selected
            if is_selected {
                let rect = header.rect;
                ui.painter().rect_stroke(
                    rect,
                    2.0,
                    egui::Stroke::new(1.5f32, ui.visuals().selection.stroke.color),
                    egui::StrokeKind::Outside,
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "scene_tree_tests.rs"]
mod tests;
