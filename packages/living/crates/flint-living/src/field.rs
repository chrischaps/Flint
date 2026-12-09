//! The wooze field's word on living's scene tables (#213, #1516, #1659).
//!
//! The tables' types, their reading, settling and preset files are
//! flint-procgen's (`scene_tables`), since a living prop's spec is procgen's
//! and the tables travel with it. What only the field can say of them is
//! here, in the package the field is: the field a `[wooze]` table makes
//! ([`WoozeTable::field`]), the table checked against it
//! ([`WoozeTable::check`]), the built-in presets and each clock knob's range
//! ([`WoozeRules`], the [`FieldRules`] procgen's readers take), and a
//! sample's four knobs ([`wooze_knobs_of`], [`SampleKnob::in_sample`]).
//!
//! Until #1659 these were flint-procgen's, behind a `living` feature that
//! linked flint-wooze: procgen's crate named a crate of the package that
//! requires procgen, the one edge ADR 0138 decision 6 refused. The words a
//! scene's problems are told in didn't change; `tests.rs` here holds them.

use flint_procgen::{FieldRules, LivingKnob, WoozeDef, WoozeIssue, WoozeKnobs, PRESET_SUFFIX};
use flint_scene::SceneFile;
use flint_schema::SchemaRegistry;
use flint_wooze::{WoozeField, WoozeSample};
use std::path::Path;

/// The wooze field's answers to procgen's readers: flint-wooze's built-in
/// presets and knob ranges.
#[derive(Debug, Clone, Copy, Default)]
pub struct WoozeRules;

impl FieldRules for WoozeRules {
    fn is_built_in(&self, name: &str) -> bool {
        flint_wooze::preset(name).is_some()
    }

    fn check_knob(&self, key: &str, value: f32) -> Result<(), String> {
        flint_wooze::check_knob_named(key, value).map(|_| ())
    }

    fn built_in_names(&self) -> String {
        let names: Vec<&str> = flint_wooze::PRESETS.iter().map(|p| p.0).collect();
        names.join(", ")
    }
}

/// [`flint_procgen::settle_scene`] held to the field: what every host that
/// plays or draws a scene with living props does after `load_scene`. The
/// package registers it as the player's and the viewer's settle step.
pub fn settle_scene(scene: &mut SceneFile, scene_path: &Path) -> flint_core::Result<()> {
    flint_procgen::settle_scene(scene, scene_path, &WoozeRules)
}

/// [`flint_procgen::apply_preset_file`] held to the field: a preset name that
/// is neither a file nor a built-in is named, with the built-ins listed, and a
/// species' clock knobs are held to their ranges.
pub fn apply_preset_file(scene: &mut SceneFile, scene_path: &Path) -> Vec<WoozeIssue> {
    flint_procgen::apply_preset_file(scene, scene_path, &WoozeRules)
}

/// What the field makes of a scene's `[wooze]` table.
pub trait WoozeTable {
    /// The field this table describes, made of whatever is good in it, and an
    /// issue for each thing that isn't.
    fn field(&self) -> (WoozeField, Vec<WoozeIssue>);

    /// Everything wrong with this table: what the field can't use, then what
    /// passes that but not the `[table.wooze]` schema
    /// ([`WoozeDef::check_with`]). What `flint validate` runs.
    fn check(&self, schemas: &SchemaRegistry) -> Vec<WoozeIssue>;
}

impl WoozeTable for WoozeDef {
    fn field(&self) -> (WoozeField, Vec<WoozeIssue>) {
        let mut issues = Vec::new();
        let global = |message: String| WoozeIssue {
            zone: None,
            message,
        };

        let base = match self.preset.as_deref() {
            None => WoozeSample::NEUTRAL,
            // `apply_preset_file` takes out every name that isn't a built-in,
            // laying in the file it names or naming the miss; one still here
            // is a scene no host settled (#807), and its preset file is lost
            Some(name) => flint_wooze::preset(name).unwrap_or_else(|| {
                issues.push(global(format!(
                    "preset '{name}' was never filled in: it is not one of {}, so it \
                     names a file (wooze/{name}{PRESET_SUFFIX}), which a host lays in \
                     with flint_procgen::settle_scene after load_scene, and this \
                     host didn't call it",
                    WoozeRules.built_in_names()
                )));
                WoozeSample::NEUTRAL
            }),
        };
        let mut field = WoozeField::new(base);
        let knobs = [
            ("amplitude", self.amplitude),
            ("step", self.step),
            ("glide", self.glide),
            ("jitter", self.jitter),
        ];
        for (name, value) in knobs {
            let Some(value) = value else { continue };
            // One at a time, so one bad knob leaves the others standing.
            let mut table = toml::Table::new();
            table.insert(name.to_string(), toml::Value::Float(f64::from(value)));
            if let Err(message) = field.set_global(&table, 0.0, 0.0) {
                issues.push(global(message));
            }
        }

        for (label, zone) in self.labelled_zones() {
            let added = match zone.as_table() {
                Some(table) => field.add_zone(table),
                None => Err(format!("{zone} must be a table")),
            };
            if let Err(message) = added {
                issues.push(WoozeIssue {
                    zone: Some(label),
                    message,
                });
            }
        }
        (field, issues)
    }

    fn check(&self, schemas: &SchemaRegistry) -> Vec<WoozeIssue> {
        self.check_with(schemas, self.field().1)
    }
}

/// A wooze sample's four knobs as a preset's `[wooze]` sets them, every one.
pub fn wooze_knobs_of(sample: &WoozeSample) -> WoozeKnobs {
    WoozeKnobs {
        amplitude: Some(sample.amplitude),
        step: Some(sample.step),
        glide: Some(sample.glide),
        jitter: Some(sample.jitter),
    }
}

/// A knob's value in a wooze sample.
pub trait SampleKnob {
    /// Its value in a wooze sample: the clock's four only.
    fn in_sample(self, sample: &WoozeSample) -> Option<f32>;
}

impl SampleKnob for LivingKnob {
    fn in_sample(self, sample: &WoozeSample) -> Option<f32> {
        self.in_wooze(&wooze_knobs_of(sample))
    }
}

#[cfg(test)]
mod tests;
