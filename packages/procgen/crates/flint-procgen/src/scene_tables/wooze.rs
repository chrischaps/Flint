//! A scene's `[wooze]` table (#213) as the field every consumer samples.
//!
//! Zones are kept as raw TOML in [`WoozeDef`], so that a malformed one can be
//! told apart and named: read through serde, a bad zone would fail the whole
//! scene with a line number. Loading a scene never fails over a zone. The player
//! warns and goes without it, and `flint validate` fails on it, through the
//! living package's `WoozeTable::check` (the field's issues, then
//! [`WoozeDef::check_with`]).
//!
//! What only the field itself can say (its built-in presets, each clock knob's
//! range, the field a table makes) is the living package's: this crate names
//! no crate of a package that requires it (#1659, ADR 0138 decision 6). A
//! reader here that needs the field's word takes it as a [`FieldRules`]:
//! flint-living's `WoozeRules`, which asks flint-wooze, or [`NoField`].

use super::{
    LivingDef, LivingEchoesDef, LivingSpeciesDef, LivingTables, LivingVarianceDef, WoozeDef,
    WoozePreset,
};
use flint_core::project::{AssetKind, Project};
use flint_core::vfs;
use flint_scene::SceneFile;
use flint_schema::{validate_component_data, SchemaRegistry};
use std::fmt;
use std::path::{Path, PathBuf};

/// What the wooze field says of names and values, for the readers here
/// ([`apply_preset_file`], [`settle_scene`](super::settle_scene), a preset's
/// and a species' `problems`). The field is the living package's (#1659):
/// flint-living's `WoozeRules` answers from flint-wooze, and a host with no
/// living package passes [`NoField`].
pub trait FieldRules {
    /// Whether `name` is one of the field's built-in presets.
    fn is_built_in(&self, name: &str) -> bool;

    /// A clock knob's value held to the field's range, `Err` saying why not.
    fn check_knob(&self, key: &str, value: f32) -> Result<(), String>;

    /// The built-in presets' names, `linklater, boil, ...`.
    fn built_in_names(&self) -> String;
}

/// No field to ask (#1516): what a build without the living package knows. A
/// preset name no file has may be a built-in and is left as written, and a
/// clock knob's range goes unchecked; a build with no living props draws
/// neither, and `[table.wooze]`'s schema still holds the table's values
/// ([`WoozeDef::check_with`]).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoField;

impl FieldRules for NoField {
    fn is_built_in(&self, _: &str) -> bool {
        true
    }

    fn check_knob(&self, _: &str, _: f32) -> Result<(), String> {
        Ok(())
    }

    fn built_in_names(&self) -> String {
        "the wooze field's built-in presets".to_string()
    }
}

/// What a preset file's name ends in: `<name>.wooze.toml`.
pub const PRESET_SUFFIX: &str = ".wooze.toml";

/// The directory a scene file is in (`.` for a bare file name).
fn scene_dir_of(scene_path: &Path) -> &Path {
    scene_path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// The preset file named `name` that a scene can see, read. `None` if there's no
/// such file, and it may yet be a built-in. A file comes before a built-in of its
/// name, as a game's schemas come before the engine's.
///
/// The file is found by the project's one asset search (`AssetKind::WoozePresets`,
/// ADR 0114): `wooze/<name>.wooze.toml` beside the scene, in each directory above
/// it up to the project root, then in the engine. The project is the one the scene
/// file is found in; a host that holds it calls [`read_preset_in`].
pub fn read_preset(scene_path: &Path, name: &str) -> Option<Result<WoozePreset, String>> {
    read_preset_in(&Project::for_scene(scene_path), scene_path, name)
}

/// [`read_preset`] in a project the host already holds.
pub fn read_preset_in(
    project: &Project,
    scene_path: &Path,
    name: &str,
) -> Option<Result<WoozePreset, String>> {
    let path = project
        .resolve(AssetKind::WoozePresets, name, scene_dir_of(scene_path))
        .ok()?;
    let parsed = vfs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|text| WoozePreset::parse(&text));
    Some(parsed.map_err(|e| format!("{}: {e}", path.display())))
}

/// The preset files a scene can see, by name, in order.
pub fn list_presets(scene_path: &Path) -> Vec<String> {
    list_presets_in(&Project::for_scene(scene_path), scene_path)
}

/// [`list_presets`] in a project the host already holds.
pub fn list_presets_in(project: &Project, scene_path: &Path) -> Vec<String> {
    let mut names: Vec<String> = project
        .list(AssetKind::WoozePresets, scene_dir_of(scene_path))
        .into_iter()
        .map(|listed| listed.name)
        .collect();
    names.sort();
    names
}

/// Where [`write_preset`] puts a scene's presets: the nearest `wooze/` that
/// exists, from beside the scene up to the project root (never the mounted
/// engine's, which a game doesn't write into), or `wooze/` beside the scene when
/// there is none yet. A file saved there is the one the scene's search finds first
/// among those that exist.
pub fn preset_save_dir(project: &Project, scene_path: &Path) -> PathBuf {
    let scene_dir = scene_dir_of(scene_path);
    let engine = project.engine_mount();
    let dirs: Vec<PathBuf> = project
        .search_dirs(AssetKind::WoozePresets, scene_dir)
        .into_iter()
        .filter(|dir| !engine.as_ref().is_some_and(|e| dir.starts_with(e)))
        .collect();
    dirs.iter()
        .find(|dir| vfs::is_dir(dir))
        .or(dirs.first())
        .cloned()
        .unwrap_or_else(|| scene_dir.join("wooze"))
}

/// Save a preset where a scene can name it: in [`preset_save_dir`]. Returns the
/// file written. Not for the web, which has no folders to put it in.
pub fn write_preset(
    scene_path: &Path,
    name: &str,
    preset: &WoozePreset,
) -> Result<PathBuf, String> {
    write_preset_in(&Project::for_scene(scene_path), scene_path, name, preset)
}

/// [`write_preset`] in a project the host already holds.
pub fn write_preset_in(
    project: &Project,
    scene_path: &Path,
    name: &str,
    preset: &WoozePreset,
) -> Result<PathBuf, String> {
    let fine = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if name.is_empty() || !name.chars().all(fine) {
        return Err(format!(
            "'{name}' can't name a preset: use letters, digits, '_' and '-'"
        ));
    }
    let dir = &preset_save_dir(project, scene_path);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(format!("{name}{PRESET_SUFFIX}"));
    std::fs::write(&path, preset.to_toml(name)).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// If a scene's `[wooze] preset` names a file, lay it under the scene's own
/// tables: whatever the scene says itself stands, as it does over a built-in.
/// The exception is `[boil]`, since a scene's `[post_process]` has no way to say
/// it hasn't set a value, and nothing to fill in with no such table: the passes
/// that boil are off. What's wrong with the file comes back to be named.
///
/// A name that is neither a file nor a built-in is taken out too, and named
/// (#807). So after this, `[wooze] preset` is unset or a built-in, and a
/// field (the living package's `WoozeTable::field`) that meets any other
/// name knows the scene was never settled and says so.
///
/// `rules` is the field's word on built-in names and knob ranges (#1659): the
/// living package's `WoozeRules`, or [`NoField`].
///
/// The scene's `[wooze]` and `[living]` are read out of its tables
/// ([`LivingTables`]) and the filled ones put back. A scene whose tables
/// don't fit their types is left as it is: [`settle_scene`](super::settle_scene)
/// refuses it first.
pub fn apply_preset_file(
    scene: &mut SceneFile,
    scene_path: &Path,
    rules: &dyn FieldRules,
) -> Vec<WoozeIssue> {
    let Ok(mut tables) = LivingTables::of(scene) else {
        return Vec::new();
    };
    let Some(def) = &mut tables.wooze else {
        return Vec::new();
    };
    let Some(name) = def.preset.clone() else {
        return Vec::new();
    };
    let found = match read_preset(scene_path, &name) {
        None if rules.is_built_in(&name) => return Vec::new(),
        None => {
            def.preset = None;
            tables.put(scene);
            return vec![WoozeIssue {
                zone: None,
                message: no_such_preset(&name, rules),
            }];
        }
        Some(found) => found,
    };
    // It's been dealt with, whichever way this goes, so nothing goes looking for
    // a built-in of that name.
    def.preset = None;
    let issue = |message: String| WoozeIssue {
        zone: None,
        message: format!("preset '{name}': {message}"),
    };
    let preset = match found {
        Ok(preset) => preset,
        Err(message) => {
            tables.put(scene);
            return vec![issue(message)];
        }
    };
    let issues: Vec<WoozeIssue> = preset.problems(rules).into_iter().map(issue).collect();

    def.amplitude = def.amplitude.or(preset.wooze.amplitude);
    def.step = def.step.or(preset.wooze.step);
    def.glide = def.glide.or(preset.wooze.glide);
    def.jitter = def.jitter.or(preset.wooze.jitter);

    let living = tables.living.get_or_insert_with(Default::default);
    *living = living.clone().over(preset.living);
    tables.put(scene);

    if let (Some(boil), Some(post)) = (preset.boil, &mut scene.post_process) {
        let on = boil.enabled.unwrap_or(true);
        if let Some(paint) = boil.kuwahara {
            post.set_boil("kuwahara", if on { paint } else { 0.0 });
        }
        if let Some(ink) = boil.contour {
            post.set_boil("contour", if on { ink } else { 0.0 });
        }
        if let Some(cadence) = boil.on {
            post.boil_on = cadence;
        }
    }
    issues
}

/// What is said of a `[wooze] preset` that is neither a file the scene can
/// see nor a built-in.
fn no_such_preset(name: &str, rules: &dyn FieldRules) -> String {
    format!(
        "preset '{name}' isn't a file in wooze/ or one of {}",
        rules.built_in_names()
    )
}

fn echoes_over(a: Option<LivingEchoesDef>, b: Option<LivingEchoesDef>) -> Option<LivingEchoesDef> {
    match (a, b) {
        (Some(a), Some(b)) => Some(LivingEchoesDef {
            count: a.count.or(b.count),
            spread: a.spread.or(b.spread),
            alpha: a.alpha.or(b.alpha),
        }),
        (a, b) => a.or(b),
    }
}

fn variance_over(
    a: Option<LivingVarianceDef>,
    b: Option<LivingVarianceDef>,
) -> Option<LivingVarianceDef> {
    match (a, b) {
        (Some(a), Some(b)) => Some(LivingVarianceDef {
            amount: a.amount.or(b.amount),
            steady: a.steady.or(b.steady),
            keep_size: a.keep_size.or(b.keep_size),
        }),
        (a, b) => a.or(b),
    }
}

impl LivingDef {
    /// This table over `under`, a field at a time, species by species.
    pub fn over(self, under: LivingDef) -> LivingDef {
        let mut species = under.species;
        for (name, mine) in self.species {
            let merged = match species.remove(&name) {
                Some(theirs) => mine.over(theirs),
                None => mine,
            };
            species.insert(name, merged);
        }
        LivingDef {
            shadows: self.shadows.or(under.shadows),
            stagger: self.stagger.or(under.stagger),
            echoes: echoes_over(self.echoes, under.echoes),
            variance: variance_over(self.variance, under.variance),
            softness: self.softness.or(under.softness),
            jitter_rate: self.jitter_rate.or(under.jitter_rate),
            species,
            row_rate: self.row_rate.or(under.row_rate),
        }
    }
}

impl LivingSpeciesDef {
    /// This species' values over `under`'s, a field at a time.
    pub fn over(self, under: LivingSpeciesDef) -> LivingSpeciesDef {
        LivingSpeciesDef {
            amplitude: self.amplitude.or(under.amplitude),
            step: self.step.or(under.step),
            glide: self.glide.or(under.glide),
            jitter: self.jitter.or(under.jitter),
            stagger: self.stagger.or(under.stagger),
            echoes: echoes_over(self.echoes, under.echoes),
            variance: variance_over(self.variance, under.variance),
            softness: self.softness.or(under.softness),
            jitter_rate: self.jitter_rate.or(under.jitter_rate),
            row_rate: self.row_rate.or(under.row_rate),
        }
    }

    /// Whether it says nothing at all.
    pub fn is_empty(&self) -> bool {
        *self == LivingSpeciesDef::default()
    }

    /// What's wrong with its values that the types can't say, each named by its
    /// key, the clock knobs' ranges by `rules` (#1659). The player makes do;
    /// `flint validate` fails.
    pub fn problems(&self, rules: &dyn FieldRules) -> Vec<String> {
        let mut problems = Vec::new();
        for (key, value) in [
            ("amplitude", self.amplitude),
            ("step", self.step),
            ("glide", self.glide),
            ("jitter", self.jitter),
        ] {
            if let Some(value) = value {
                if let Err(problem) = rules.check_knob(key, value) {
                    problems.push(problem);
                }
            }
        }
        problems.extend(props_problems(
            self.stagger.as_deref(),
            self.echoes,
            self.variance,
            self.softness,
            self.jitter_rate,
            self.row_rate,
        ));
        problems
    }
}

/// Stagger, echoes, variance, softness and the jitter and row rates, wherever
/// a table holds them.
fn props_problems(
    stagger: Option<&str>,
    echoes: Option<LivingEchoesDef>,
    variance: Option<LivingVarianceDef>,
    softness: Option<f32>,
    jitter_rate: Option<f32>,
    row_rate: Option<f32>,
) -> Vec<String> {
    let mut problems = Vec::new();
    if let Some(name) = stagger {
        if !["none", "per_level", "per_branch"].contains(&name) {
            problems.push(format!(
                "stagger = \"{name}\" isn't \"none\", \"per_level\" or \"per_branch\""
            ));
        }
    }
    let mut unit = |key: &str, value: Option<f32>| {
        if let Some(value) = value {
            if !(0.0..=1.0).contains(&value) {
                problems.push(format!("{key} = {value} must be in [0.0, 1.0]"));
            }
        }
    };
    if let Some(echoes) = echoes {
        unit("echoes.alpha", echoes.alpha);
    }
    if let Some(variance) = variance {
        unit("variance.amount", variance.amount);
        unit("variance.steady", variance.steady);
    }
    unit("softness", softness);
    if let Some(rate) = jitter_rate {
        let max = crate::JITTER_RATE_MAX;
        if !(0.0..=max).contains(&rate) {
            problems.push(format!("jitter_rate = {rate} must be in [0.0, {max:?}]"));
        }
    }
    if let Some(rate) = row_rate {
        let max = crate::ROW_RATE_MAX;
        if !(0.0..=max).contains(&rate) {
            problems.push(format!("row_rate = {rate} must be in [0.0, {max:?}]"));
        }
    }
    problems
}

impl WoozePreset {
    /// A preset file's text. A wrong key is an error, and says which.
    pub fn parse(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| e.message().to_string())
    }

    /// What's wrong with its values that the types can't say, for the knobs the
    /// field doesn't check itself, and its species' clock knobs by `rules`
    /// (#1659). The player makes do; `flint validate` fails.
    pub fn problems(&self, rules: &dyn FieldRules) -> Vec<String> {
        let mut problems = props_problems(
            self.living.stagger.as_deref(),
            self.living.echoes,
            self.living.variance,
            self.living.softness,
            self.living.jitter_rate,
            self.living.row_rate,
        );
        for (name, species) in &self.living.species {
            for problem in species.problems(rules) {
                problems.push(format!("species '{name}': {problem}"));
            }
        }
        if let Some(on) = self.boil.and_then(|boil| boil.on) {
            if !(1..=3).contains(&on) {
                problems.push(format!("boil.on = {on} must be 1, 2 or 3"));
            }
        }
        problems
    }

    /// The file's text. Each number is written as briefly as reads back to the
    /// same bits, so a value that's saved and loaded looks exactly as it did.
    pub fn to_toml(&self, name: &str) -> String {
        fn line(out: &mut String, key: &str, value: Option<impl fmt::Debug>) {
            if let Some(value) = value {
                out.push_str(&format!("{key} = {value:?}\n"));
            }
        }
        /// An inline table of the fields set, or `None` if none are, so a file
        /// never says `echoes = {  }`.
        fn inline(fields: &[(&str, Option<String>)]) -> Option<String> {
            let set: Vec<String> = fields
                .iter()
                .filter_map(|(key, value)| value.as_ref().map(|value| format!("{key} = {value}")))
                .collect();
            (!set.is_empty()).then(|| format!("{{ {} }}", set.join(", ")))
        }
        let number = |value: Option<f32>| value.map(|value| format!("{value:?}"));

        let mut out = format!(
            "# A saved look for Living Props. In a scene: [wooze] preset = \"{name}\"\n\n[wooze]\n"
        );
        line(&mut out, "amplitude", self.wooze.amplitude);
        line(&mut out, "step", self.wooze.step);
        line(&mut out, "glide", self.wooze.glide);
        line(&mut out, "jitter", self.wooze.jitter);

        out.push_str("\n[living]\n");
        line(&mut out, "shadows", self.living.shadows.as_deref());
        line(&mut out, "stagger", self.living.stagger.as_deref());
        line(&mut out, "softness", self.living.softness);
        line(&mut out, "jitter_rate", self.living.jitter_rate);
        line(&mut out, "row_rate", self.living.row_rate);
        if let Some(echoes) = self.living.echoes {
            let table = inline(&[
                ("count", echoes.count.map(|count| count.to_string())),
                ("spread", number(echoes.spread)),
                ("alpha", number(echoes.alpha)),
            ]);
            if let Some(table) = table {
                out.push_str(&format!("echoes = {table}\n"));
            }
        }
        if let Some(variance) = self.living.variance {
            let table = inline(&[
                ("amount", number(variance.amount)),
                ("steady", number(variance.steady)),
                ("keep_size", variance.keep_size.map(|keep| keep.to_string())),
            ]);
            if let Some(table) = table {
                out.push_str(&format!("variance = {table}\n"));
            }
        }
        for (name, species) in &self.living.species {
            out.push_str(&format!("\n[living.species.{name}]\n"));
            if species.is_empty() {
                out.push_str("# No values of its own: loading this gives it the grove's.\n");
            }
            line(&mut out, "amplitude", species.amplitude);
            line(&mut out, "step", species.step);
            line(&mut out, "glide", species.glide);
            line(&mut out, "jitter", species.jitter);
            line(&mut out, "stagger", species.stagger.as_deref());
            line(&mut out, "softness", species.softness);
            line(&mut out, "jitter_rate", species.jitter_rate);
            line(&mut out, "row_rate", species.row_rate);
            if let Some(echoes) = species.echoes {
                let table = inline(&[
                    ("count", echoes.count.map(|count| count.to_string())),
                    ("spread", number(echoes.spread)),
                    ("alpha", number(echoes.alpha)),
                ]);
                if let Some(table) = table {
                    out.push_str(&format!("echoes = {table}\n"));
                }
            }
            if let Some(variance) = species.variance {
                let table = inline(&[
                    ("amount", number(variance.amount)),
                    ("steady", number(variance.steady)),
                    ("keep_size", variance.keep_size.map(|keep| keep.to_string())),
                ]);
                if let Some(table) = table {
                    out.push_str(&format!("variance = {table}\n"));
                }
            }
        }

        if let Some(boil) = self.boil {
            out.push_str("\n[boil]\n");
            line(&mut out, "enabled", boil.enabled);
            line(&mut out, "kuwahara", boil.kuwahara);
            line(&mut out, "contour", boil.contour);
            line(&mut out, "on", boil.on);
        }
        out
    }
}

/// Something wrong with a `[wooze]` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WoozeIssue {
    /// The zone it's about, by name, or by its place in the list if it has none.
    /// `None` for the table's global values.
    pub zone: Option<String>,
    /// What's wrong with it.
    pub message: String,
}

impl fmt::Display for WoozeIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.zone {
            Some(zone) => write!(f, "wooze zone '{zone}': {}", self.message),
            None => write!(f, "[wooze]: {}", self.message),
        }
    }
}

impl WoozeDef {
    /// The global knobs it sets itself, as a preset's `[wooze]` holds them.
    pub fn knobs(&self) -> super::WoozeKnobs {
        super::WoozeKnobs {
            amplitude: self.amplitude,
            step: self.step,
            glide: self.glide,
            jitter: self.jitter,
        }
    }

    /// Each `[[wooze.zone]]` entry with the name its issues go under: its
    /// own, or `zone <n>`, counting from 1. The field (the living package's
    /// `WoozeTable::field`) and [`check_with`](Self::check_with) name a zone
    /// the same way, so one mistake isn't reported twice.
    pub fn labelled_zones(&self) -> impl Iterator<Item = (String, &toml::Value)> {
        (self.zone.iter().enumerate()).map(|(i, zone)| (zone_label(zone, i), zone))
    }

    /// Everything wrong with this table: first `field`, what the field itself
    /// can't use, which says the most, and then anything that passes that but
    /// not the `[table.wooze]` schema (and its `zone` field's, for a zone),
    /// which a game's own schemas can tighten. One issue a zone at most, so
    /// that one mistake isn't reported twice.
    ///
    /// `field` is the field's issues (#1659): the living package's
    /// `WoozeTable::check` passes what its field made of the table. With none,
    /// as a build without the package has, this is the schema's half alone
    /// (#1516).
    pub fn check_with(&self, schemas: &SchemaRegistry, field: Vec<WoozeIssue>) -> Vec<WoozeIssue> {
        let mut issues = field;
        let table_schema = schemas.get_table("wooze");

        let global_is_fine = issues.iter().all(|issue| issue.zone.is_some());
        if let (true, Some(schema)) = (global_is_fine, table_schema) {
            let mut table = toml::Table::new();
            if let Some(name) = &self.preset {
                table.insert("preset".into(), toml::Value::String(name.clone()));
            }
            let knobs = [
                ("amplitude", self.amplitude),
                ("step", self.step),
                ("glide", self.glide),
                ("jitter", self.jitter),
            ];
            for (name, value) in knobs {
                if let Some(value) = value {
                    table.insert(name.into(), toml::Value::Float(f64::from(value)));
                }
            }
            if let Err(e) = validate_component_data(schema, &toml::Value::Table(table)) {
                issues.push(WoozeIssue {
                    zone: None,
                    message: e.to_string(),
                });
            }
        }

        if let Some(schema) = table_schema.and_then(zone_schema) {
            let schema = &schema;
            for (label, zone) in self.labelled_zones() {
                if issues
                    .iter()
                    .any(|issue| issue.zone.as_deref() == Some(&label))
                {
                    continue;
                }
                if let Err(e) = validate_component_data(schema, zone) {
                    issues.push(WoozeIssue {
                        zone: Some(label),
                        message: e.to_string(),
                    });
                }
            }
        }
        issues
    }
}

/// What `[table.wooze]` says one `[[wooze.zone]]` entry holds: the fields of its
/// `zone` array's element, as a schema of their own.
fn zone_schema(wooze: &flint_schema::TableSchema) -> Option<flint_schema::TableSchema> {
    let flint_schema::FieldType::Array { element } = &wooze.get_field("zone")?.field_type else {
        return None;
    };
    let flint_schema::FieldType::Fields { fields } = &**element else {
        return None;
    };
    Some(flint_schema::TableSchema {
        name: "wooze.zone".to_string(),
        description: None,
        fields: fields.clone(),
        panel: None,
        retired: Default::default(),
    })
}

/// A zone's name, or `zone <n>`, counting from 1, if it hasn't got one.
fn zone_label(zone: &toml::Value, index: usize) -> String {
    match zone.get("name").and_then(|name| name.as_str()) {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => format!("zone {}", index + 1),
    }
}

// What reads the field the preset makes is the living package's to test
// (#1659): flint-living's `field::tests`.
#[cfg(test)]
mod preset_tests {
    use super::*;
    use crate::scene_tables::{BoilDef, WoozeKnobs};

    fn tuned() -> WoozePreset {
        WoozePreset {
            wooze: WoozeKnobs {
                amplitude: Some(0.7),
                // Neither reads back from a rounded decimal.
                step: Some(1.0 / 3.0),
                glide: Some(0.1 + 0.2),
                jitter: Some(2.0),
            },
            living: LivingDef {
                shadows: None,
                stagger: Some("per_branch".into()),
                echoes: Some(LivingEchoesDef {
                    count: Some(3),
                    spread: Some(1.8),
                    alpha: Some(0.15),
                }),
                variance: Some(LivingVarianceDef {
                    amount: Some(1.0),
                    steady: Some(0.0),
                    keep_size: Some(false),
                }),
                softness: Some(0.35),
                jitter_rate: Some(1.0 / 3.0 + 1.0),
                row_rate: Some(0.1 + 0.6),
                species: [(
                    "grove_thorn".to_string(),
                    LivingSpeciesDef {
                        step: Some(0.1 + 0.15),
                        stagger: Some("none".into()),
                        softness: Some(0.7),
                        jitter_rate: Some(0.5),
                        row_rate: Some(3.0),
                        echoes: Some(LivingEchoesDef {
                            count: Some(1),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                )]
                .into(),
            },
            boil: Some(BoilDef {
                enabled: Some(true),
                kuwahara: Some(0.5),
                contour: Some(1.25),
                on: Some(3),
            }),
        }
    }

    /// A folder of its own, whoever else is running, gone when dropped.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("flint_preset_{name}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn scene(&self) -> PathBuf {
            self.0.join("grove.scene.toml")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_saved_preset_reads_back_to_the_same_bits() {
        let preset = tuned();
        let text = preset.to_toml("x");
        assert_eq!(WoozePreset::parse(&text).unwrap(), preset, "{text}");
        assert_eq!(preset.problems(&NoField), Vec::<String>::new());
    }

    #[test]
    fn whole_numbers_stay_floats_and_the_file_says_how_to_use_it() {
        let text = tuned().to_toml("misty");
        assert!(text.contains("jitter = 2.0"), "{text}");
        assert!(text.contains("preset = \"misty\""), "{text}");
        assert!(text.contains("keep_size = false"), "{text}");
    }

    #[test]
    fn a_scene_can_name_what_was_saved_beside_it() {
        let folder = Folder::new("beside");
        let scene_path = folder.scene();
        let path = write_preset(&scene_path, "misty", &tuned()).unwrap();
        assert!(path.ends_with("wooze/misty.wooze.toml"), "{path:?}");
        assert_eq!(list_presets(&scene_path), ["misty"]);
        assert_eq!(read_preset(&scene_path, "misty").unwrap().unwrap(), tuned());
        assert!(read_preset(&scene_path, "linklater").is_none());
    }

    #[test]
    fn a_scene_in_a_levels_folder_finds_the_games_presets() {
        let folder = Folder::new("levels");
        let levels = folder.0.join("levels");
        std::fs::create_dir_all(&levels).unwrap();
        std::fs::create_dir_all(folder.0.join("wooze")).unwrap();
        let scene_path = levels.join("grove.scene.toml");
        write_preset(&scene_path, "misty", &tuned()).unwrap();
        assert!(folder.0.join("wooze/misty.wooze.toml").is_file());
        assert!(!levels.join("wooze").exists());
        assert_eq!(list_presets(&scene_path), ["misty"]);
    }

    #[test]
    fn a_scene_two_folders_deep_finds_and_saves_to_the_projects_presets() {
        // ADR 0114: before the one resolver a preset was looked for beside
        // the scene and one level up, and no further.
        let folder = Folder::new("deep");
        let deep = folder.0.join("scenes/act1/cave");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::create_dir_all(folder.0.join("wooze")).unwrap();
        std::fs::write(folder.0.join("flint.toml"), "").unwrap();
        let scene_path = deep.join("grove.scene.toml");
        std::fs::write(&scene_path, "").unwrap();

        // Saved into the nearest wooze/ that exists: the project's.
        let saved = write_preset(&scene_path, "misty", &tuned()).unwrap();
        assert_eq!(saved, folder.0.join("wooze").join("misty.wooze.toml"));
        assert!(!deep.join("wooze").exists());
        assert_eq!(list_presets(&scene_path), ["misty"]);
        assert_eq!(read_preset(&scene_path, "misty").unwrap().unwrap(), tuned());

        // A nearer folder, once there is one, is where the next save goes,
        // and its file hides the project's of the same name.
        std::fs::create_dir_all(folder.0.join("scenes/wooze")).unwrap();
        let mut nearer = tuned();
        nearer.wooze.step = Some(0.125);
        let saved = write_preset(&scene_path, "misty", &nearer).unwrap();
        assert_eq!(
            saved,
            folder.0.join("scenes/wooze").join("misty.wooze.toml")
        );
        assert_eq!(read_preset(&scene_path, "misty").unwrap().unwrap(), nearer);
        assert_eq!(list_presets(&scene_path), ["misty"]);
    }

    #[test]
    fn a_preset_needs_a_name_that_can_be_a_file() {
        let folder = Folder::new("names");
        for bad in ["", "../up", "a b", "a.b"] {
            assert!(
                write_preset(&folder.scene(), bad, &tuned()).is_err(),
                "{bad}"
            );
        }
        assert!(list_presets(&folder.scene()).is_empty());
    }

    fn scene_naming(extra: &str) -> SceneFile {
        toml::from_str(&format!(
            "[scene]\nname = \"g\"\n[wooze]\npreset = \"misty\"\n{extra}"
        ))
        .unwrap()
    }

    #[test]
    fn values_out_of_range_are_named() {
        let mut preset = tuned();
        preset.living.stagger = Some("sideways".into());
        preset.living.variance.as_mut().unwrap().amount = Some(1.5);
        preset.boil.as_mut().unwrap().on = Some(7);
        let problems = preset.problems(&NoField).join("\n");
        for word in ["sideways", "variance.amount", "boil.on"] {
            assert!(problems.contains(word), "{word} in {problems}");
        }
    }

    #[test]
    fn boil_off_loads_as_no_boil() {
        let folder = Folder::new("off");
        let mut preset = tuned();
        preset.boil.as_mut().unwrap().enabled = Some(false);
        write_preset(&folder.scene(), "misty", &preset).unwrap();
        let mut scene = scene_naming("[post_process]\nbloom_enabled = true\n");
        apply_preset_file(&mut scene, &folder.scene(), &NoField);
        let post = scene.post_process.unwrap();
        assert_eq!(
            (post.boil("kuwahara"), post.boil("contour")),
            (Some(0.0), Some(0.0))
        );
    }

    /// A preset's boil beats the scene's own, in either spelling (#599).
    #[test]
    fn a_preset_boil_beats_the_scenes_style_table() {
        let folder = Folder::new("table");
        write_preset(&folder.scene(), "misty", &tuned()).unwrap();
        let mut scene = scene_naming(
            "[post_process]\n[post_process.styles.contour]\nboil = 0.2\nwidth = 2.0\n",
        );
        apply_preset_file(&mut scene, &folder.scene(), &NoField);
        let post = scene.post_process.unwrap();
        assert_eq!(post.boil("contour"), Some(1.25));
        assert_eq!(post.styles["contour"]["width"].as_float(), Some(2.0));
        assert!(!post.styles.contains_key("kuwahara"));
    }
}

#[cfg(test)]
mod species_tests {
    use crate::scene_tables::{living_of, LivingDef};
    use flint_scene::SceneFile;

    #[test]
    fn a_scene_says_what_one_species_does_and_a_wrong_key_fails() {
        let scene: SceneFile = toml::from_str(
            r#"
            [scene]
            name = "s"
            [living]
            stagger = "per_level"
            [living.species.grove_thorn]
            step = 0.25
            stagger = "none"
            echoes = { count = 1 }
            "#,
        )
        .unwrap();
        let living = living_of(&scene).unwrap();
        let thorn = &living.species["grove_thorn"];
        assert_eq!(thorn.step, Some(0.25));
        assert_eq!(thorn.echoes.unwrap().count, Some(1));
        assert_eq!(living.stagger.as_deref(), Some("per_level"));

        let wrong = toml::from_str::<LivingDef>("[species.grove_thorn]\nstepp = 1.0\n");
        assert!(wrong.unwrap_err().to_string().contains("stepp"));
    }

    #[test]
    fn a_scenes_species_beat_a_presets_a_field_at_a_time() {
        let scene: LivingDef =
            toml::from_str("[species.thorn]\nstep = 0.25\nechoes = { count = 1 }\n").unwrap();
        let preset: LivingDef = toml::from_str(
            "[species.thorn]\nstep = 2.0\nglide = 0.4\nechoes = { alpha = 0.3 }\n\
             [species.oak]\njitter = 0.5\n",
        )
        .unwrap();
        let both = scene.over(preset);
        let thorn = &both.species["thorn"];
        assert_eq!((thorn.step, thorn.glide), (Some(0.25), Some(0.4)));
        let echoes = thorn.echoes.unwrap();
        assert_eq!((echoes.count, echoes.alpha), (Some(1), Some(0.3)));
        assert_eq!(both.species["oak"].jitter, Some(0.5));
    }
}

/// No wooze field (#1516, #1659): the tables still read and settle, and what
/// only the field could judge is left alone.
#[cfg(test)]
mod no_field_tests {
    use super::*;
    use crate::scene_tables::{living_of, wooze_of};

    fn scene(table: &str) -> SceneFile {
        toml::from_str(&format!("[scene]\nname = \"g\"\n{table}")).unwrap()
    }

    #[test]
    fn a_preset_no_file_has_is_left_as_written() {
        let path = std::env::temp_dir().join(format!(
            "flint_no_field_{}/grove.scene.toml",
            std::process::id()
        ));
        let mut file = scene("[wooze]\npreset = \"linklatter\"\n");
        assert!(apply_preset_file(&mut file, &path, &NoField).is_empty());
        assert_eq!(
            wooze_of(&file).unwrap().preset.as_deref(),
            Some("linklatter")
        );
    }

    #[test]
    fn a_knob_out_of_the_fields_range_goes_unsaid_but_the_rest_is_held() {
        let file =
            scene("[living.species.oak]\nglide = 4.0\nsoftness = 2.0\nstagger = \"sideways\"\n");
        let living = living_of(&file).unwrap();
        let problems = living.species["oak"].problems(&NoField);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems.iter().any(|p| p.starts_with("softness")));
        assert!(problems.iter().any(|p| p.starts_with("stagger")));
    }

    #[test]
    fn check_with_no_field_is_the_schemas_half() {
        let def = wooze_of(&scene("[wooze]\namplitude = 3.5\n")).unwrap();
        assert!(def
            .check_with(&SchemaRegistry::new(), Vec::new())
            .is_empty());
    }
}
