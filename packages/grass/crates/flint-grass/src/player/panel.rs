//! The F3 grass panel (debug-hud's `GrassDebugPanel` until #1742): the
//! grass package's, made at the kernel's `ScenePanels` point for a scene
//! with a `grass_ground` or a `terrain`, as the particles' panel is. It
//! learns its grass from the renderer's grass feature at its first sync (a
//! scene's grass is the bind's, after the panels' point is asked), and
//! hands the feature each edit.

use crate::config::{
    GrassConfig, GrassKey, GrassKind, GrassPreset, GrassValue, ENABLED_FIELD, GRASS_KEYS,
    PRESET_FIELD,
};
use crate::render::GrassFeature;
use flint_core::components as comp;
use flint_package::panels::{DebugPanel, PanelCtx, PanelScene};
use flint_scene::SceneDocument;
use flint_widgets::{drag_f32, drag_vec3, drag_xyz};
use std::path::PathBuf;

// ---------------------------------------------------------------------------
// Panel struct
// ---------------------------------------------------------------------------

/// The panel for a scene that may grow grass: one with a `grass_ground`, or
/// a `terrain` (whose grass a recipe or a script may turn on).
pub fn for_scene(scene: &PanelScene) -> Option<Box<dyn DebugPanel>> {
    let world = scene.world;
    let has = |c: &str| !world.entities_with_component(c).is_empty();
    (has(comp::GRASS_GROUND) || has(crate::components::TERRAIN))
        .then(|| Box::new(GrassDebugPanel::waiting()) as Box<dyn DebugPanel>)
}

/// The F3 grass panel. Its rows are the grass keys' own list
/// (`crate::config::GRASS_KEYS`, #1788): a row a key, under its
/// group's heading, dragged over the key's range, so a new key is in the
/// panel, its copied TOML and its commit the day it is in the list.
pub struct GrassDebugPanel {
    config: GrassConfig,
    original: GrassConfig,
    scene_path: PathBuf,
    terrain_entity_name: String,
    /// The component whose `grass.*` fields a commit patches.
    component: &'static str,
    open: bool,
    dirty: bool,
    density_changed: bool,
    /// It has read the scene's grass from the renderer (#1742).
    found: bool,
}

fn preset_value(preset: GrassPreset) -> toml::Value {
    toml::Value::String(preset.name().to_string())
}

/// The keys a change of which needs the tufts' buffer sized again: how
/// many there are, and how far and how thinly they reach.
const SIZES_THE_BUFFER: &[&str] = &["density", "max_distance", "lod_distance"];

impl GrassDebugPanel {
    pub fn new(config: GrassConfig, scene_path: PathBuf, terrain_entity_name: String) -> Self {
        Self {
            original: config.clone(),
            config,
            scene_path,
            terrain_entity_name,
            component: crate::components::TERRAIN,
            open: false,
            dirty: false,
            density_changed: false,
            found: true,
        }
    }

    /// A panel that reads its grass from the renderer at its first sync.
    pub fn waiting() -> Self {
        Self {
            found: false,
            ..Self::new(GrassConfig::default(), PathBuf::new(), String::new())
        }
    }

    /// Commit to `component`'s fields instead of the `terrain`'s, for grass
    /// on a `grass_ground` (ADR 0089).
    pub fn with_component(mut self, component: &'static str) -> Self {
        self.component = component;
        self
    }

    /// Read-only access to the working config for the player to push to the renderer.
    pub fn config(&self) -> &GrassConfig {
        &self.config
    }

    /// Whether the density field specifically changed (requires buffer reallocation).
    pub fn density_changed(&self) -> bool {
        self.density_changed
    }

    /// Clear the density_changed flag after the player has handled reallocation.
    pub fn clear_density_changed(&mut self) {
        self.density_changed = false
    }

    // -----------------------------------------------------------------------
    // Private helpers
    // -----------------------------------------------------------------------

    /// The grass as a snippet that stands alone: `grass.enabled`, the
    /// preset when it isn't the default one, and each key that differs
    /// from what that preset alone gives. Pasted into a component with no
    /// grass keys of its own, it reads back as this panel's grass.
    fn whole(&self) -> Vec<(String, toml::Value)> {
        let c = &self.config;
        let mut out = vec![(ENABLED_FIELD.to_string(), toml::Value::Boolean(c.enabled))];
        if c.preset != GrassPreset::default() {
            out.push((PRESET_FIELD.to_string(), preset_value(c.preset)));
        }
        let preset = GrassConfig::of_preset(c.preset);
        for key in GRASS_KEYS {
            let value = (key.get)(c);
            if value != (key.get)(&preset) {
                out.push((key.field(), value.to_toml()));
            }
        }
        out
    }

    /// What a commit patches into a component whose table is `in_file`:
    /// only the keys the file would otherwise read differently from the
    /// panel, so a scene keeps what it means and gains no line it doesn't
    /// need. A key the file writes reads as written; one it leaves out
    /// reads as the grass was when the panel opened, or, once the preset
    /// is changed, as the new preset lays it (`GrassConfig::lay_preset`).
    fn patches(&self, in_file: &toml::Table) -> Vec<(String, toml::Value)> {
        let c = &self.config;
        let mut out = Vec::new();
        let file_on = in_file.get(ENABLED_FIELD).and_then(toml::Value::as_bool);
        if file_on.unwrap_or(self.original.enabled) != c.enabled {
            out.push((ENABLED_FIELD.to_string(), toml::Value::Boolean(c.enabled)));
        }
        let preset_moved = c.preset != self.original.preset;
        if preset_moved {
            out.push((PRESET_FIELD.to_string(), preset_value(c.preset)));
        }
        let mut laid = self.original.clone();
        laid.lay_preset(c.preset);
        for key in GRASS_KEYS {
            let value = (key.get)(c);
            let field = key.field();
            let unpatched = match in_file.get(&field) {
                Some(written) => GrassValue::from_toml(key.kind, written).ok(),
                None if preset_moved => Some((key.get)(&laid)),
                None => Some((key.get)(&self.original)),
            };
            if unpatched != Some(value) {
                out.push((field, value.to_toml()));
            }
        }
        out
    }

    /// Format the current config as `"grass.*" = value` TOML snippet.
    fn format_toml(&self) -> String {
        self.whole()
            .into_iter()
            .map(|(field, value)| format!("\"{field}\" = {value}\n"))
            .collect()
    }

    /// Patch the grass fields the panel changed into the scene file and save.
    fn commit_to_file(&self) -> Result<(), String> {
        let mut doc = SceneDocument::from_file(&self.scene_path)?;
        let entity = &self.terrain_entity_name;
        // The component's table as the file writes it now
        let in_file = toml::from_str::<toml::Table>(&doc.to_string())
            .ok()
            .and_then(|scene| {
                scene
                    .get("entities")?
                    .get(entity)?
                    .get(self.component)?
                    .as_table()
                    .cloned()
            })
            .unwrap_or_default();
        for (field, value) in self.patches(&in_file) {
            doc.patch_field(entity, self.component, &field, &value)?;
        }
        doc.save(&self.scene_path)
    }

    /// One key's row. True when the value moved.
    fn row(&mut self, ui: &mut egui::Ui, key: &GrassKey) -> bool {
        let range = f64::from(key.min)..=f64::from(key.max);
        let speed = f64::from((key.max - key.min) / 200.0).max(0.0005);
        let mut value = (key.get)(&self.config);
        let changed = match (&mut value, key.kind) {
            (GrassValue::F32(v), _) => drag_f32(ui, key.label, v, speed, range),
            (GrassValue::U32(v), _) => {
                let mut whole = *v as i32;
                let moved = ui
                    .horizontal(|ui| {
                        ui.label(key.label);
                        ui.add(
                            egui::DragValue::new(&mut whole).range(key.min as i32..=key.max as i32),
                        )
                        .changed()
                    })
                    .inner;
                *v = whole.max(0) as u32;
                moved
            }
            (GrassValue::Bool(v), _) => ui.checkbox(v, key.label).changed(),
            (GrassValue::Vec3(v), GrassKind::Rgb) => drag_vec3(ui, key.label, v, 0.005, range),
            (GrassValue::Vec3(v), _) => drag_xyz(ui, key.label, v, 0.01, range),
        };
        if changed {
            (key.set)(&mut self.config, value);
            self.config.settle();
            if SIZES_THE_BUFFER.contains(&key.name) {
                self.density_changed = true;
            }
        }
        changed
    }
}

// ---------------------------------------------------------------------------
// DebugPanel impl
// ---------------------------------------------------------------------------

impl DebugPanel for GrassDebugPanel {
    fn name(&self) -> &str {
        "Grass Debug"
    }

    fn weight(&self) -> u32 {
        22
    }

    /// The scene's grass, the first frame there is some; then each edit to
    /// the renderer's grass feature: a new density reallocates the blades.
    fn sync(&mut self, ctx: &mut PanelCtx) {
        let Some(feature) = ctx.renderer.feature_mut::<GrassFeature>() else {
            return;
        };
        if !self.found {
            let Some(bound) = feature.bound() else {
                return;
            };
            let open = self.open;
            *self = Self::new(
                bound.config.clone(),
                PathBuf::from(ctx.scene_path),
                bound.entity_name.clone(),
            )
            .with_component(bound.component);
            self.open = open;
            return;
        }
        if !self.dirty {
            return;
        }
        if self.density_changed {
            feature.reload_grass_config(ctx.device, self.config.clone());
            self.density_changed = false;
        } else {
            feature.set_grass_config(self.config.clone());
        }
        self.dirty = false;
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        if !self.found {
            ui.label("No grass in this scene");
            return;
        }
        let mut changed = false;

        // --- Enable toggle ---
        changed |= ui.checkbox(&mut self.config.enabled, "Enabled").changed();

        // --- Preset: lays its bundle of keys over the look ---
        let mut picked = None;
        ui.horizontal(|ui| {
            ui.label("Preset");
            egui::ComboBox::from_id_salt("grass_preset")
                .selected_text(self.config.preset.name())
                .show_ui(ui, |ui| {
                    for preset in GrassPreset::ALL {
                        if ui
                            .selectable_label(self.config.preset == *preset, preset.name())
                            .clicked()
                        {
                            picked = Some(*preset);
                        }
                    }
                });
        })
        .response
        .on_hover_text(
            "A bundle of the keys below to start from. Picking one lays it over the look; \
             the colours, the reach and the wind's direction stay",
        );
        if let Some(preset) = picked {
            self.config.lay_preset(preset);
            self.density_changed = true;
            changed = true;
        }

        ui.separator();

        // --- A section a group of keys, in the list's order ---
        let mut groups: Vec<&'static str> = Vec::new();
        for key in GRASS_KEYS {
            if !groups.contains(&key.group) {
                groups.push(key.group);
            }
        }
        for group in groups {
            egui::CollapsingHeader::new(group)
                .default_open(true)
                .show(ui, |ui| {
                    for key in GRASS_KEYS.iter().filter(|k| k.group == group) {
                        // The comb's keys do nothing until the wooze is on
                        let idle = group == "Wooze" && key.name != "wooze" && !self.config.wooze;
                        ui.add_enabled_ui(!idle, |ui| {
                            let before = ui.next_widget_position();
                            changed |= self.row(ui, key);
                            let rect = egui::Rect::from_min_max(before, ui.min_rect().max);
                            ui.interact(rect, ui.id().with(key.name), egui::Sense::hover())
                                .on_hover_text(key.help);
                        });
                    }
                });
        }

        if changed {
            self.dirty = true;
        }

        ui.separator();

        // --- Bottom toolbar ---
        ui.horizontal(|ui| {
            if ui.button("Reset").clicked() {
                self.config = self.original.clone();
                self.dirty = true;
                self.density_changed = true;
            }

            if ui.button("Copy TOML").clicked() {
                let snippet = self.format_toml();
                ui.ctx().copy_text(snippet);
            }

            if ui.button("Commit to File").clicked() {
                if let Err(e) = self.commit_to_file() {
                    tracing::error!("GrassDebugPanel: commit_to_file failed: {}", e);
                }
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(config: GrassConfig) -> GrassDebugPanel {
        GrassDebugPanel::new(config, PathBuf::from("scene.toml"), "hills".into())
    }

    fn on() -> GrassConfig {
        GrassConfig {
            enabled: true,
            ..Default::default()
        }
    }

    fn read(text: &str, base: &GrassConfig) -> GrassConfig {
        let table: toml::Value = toml::from_str(text).unwrap();
        let reports = flint_ecs::ReadReports::default();
        let view = flint_ecs::ComponentView::of("hills", "terrain", Some(&table), &reports);
        GrassConfig::over(&view, base)
    }

    #[test]
    fn a_copy_is_the_preset_and_what_differs_from_it() {
        // Untouched defaults: on, and nothing else
        assert_eq!(panel(on()).format_toml(), "\"grass.enabled\" = true\n");

        // A key moved in the panel is written, with the number as typed
        let mut moved = panel(on());
        moved.config.blade_width = 0.05;
        moved.config.blades = 6;
        assert_eq!(
            moved.format_toml(),
            "\"grass.enabled\" = true\n\"grass.blades\" = 6\n\"grass.blade_width\" = 0.05\n"
        );

        // A preset picked is its name, and none of the keys it sets
        let mut toon = panel(on());
        toon.config.lay_preset(GrassPreset::Toon);
        assert_eq!(
            toon.format_toml(),
            "\"grass.enabled\" = true\n\"grass.preset\" = \"toon\"\n"
        );
        // ...until one of them is moved off the preset
        toon.config.color_bands = 5;
        assert!(toon.format_toml().ends_with("\"grass.color_bands\" = 5\n"));

        // Pasted where there is no grass yet, it is the panel's grass
        toon.config.color_tip = [0.4, 0.5, 0.1];
        toon.config.wooze = true;
        assert_eq!(
            read(&toon.format_toml(), &GrassConfig::default()),
            toon.config
        );
    }

    /// The file's component after a commit: its table with the patches in.
    fn committed(p: &GrassDebugPanel, file: &str) -> String {
        let mut table: toml::Table = toml::from_str(file).unwrap();
        for (field, value) in p.patches(&table.clone()) {
            table.insert(field, value);
        }
        toml::to_string(&table).unwrap()
    }

    #[test]
    fn a_commit_patches_only_what_the_file_would_read_differently() {
        // The scene: a recipe's wild grass, with a height of its own
        let mut recipe = GrassConfig::of_preset(GrassPreset::Wild);
        recipe.enabled = true;
        recipe.color_tip = [0.4, 0.5, 0.1];
        let file = "\"grass.blade_height\" = 0.5\n";
        let opened = read(file, &recipe);

        // Nothing touched: nothing patched
        let untouched = panel(opened.clone());
        assert!(untouched.patches(&toml::from_str(file).unwrap()).is_empty());

        // One key dragged: that key alone
        let mut dragged = panel(opened.clone());
        dragged.config.gloss = 0.7;
        let patches = dragged.patches(&toml::from_str(file).unwrap());
        assert_eq!(patches.len(), 1, "{patches:?}");
        assert_eq!(patches[0].0, "grass.gloss");
        assert_eq!(read(&committed(&dragged, file), &recipe), dragged.config);

        // A preset picked: its name, and the height the file had written
        // over it (the file's 0.5 would otherwise still win)
        let mut tufts = panel(opened);
        tufts.config.lay_preset(GrassPreset::Tufts);
        let names: Vec<String> = tufts
            .patches(&toml::from_str(file).unwrap())
            .into_iter()
            .map(|(field, _)| field)
            .collect();
        assert_eq!(names, ["grass.preset", "grass.blade_height"]);
        let after = read(&committed(&tufts, file), &recipe);
        assert_eq!(after, tufts.config);
        assert_eq!(
            after.color_tip,
            [0.4, 0.5, 0.1],
            "the recipe's palette stays"
        );
    }
}
