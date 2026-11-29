//! Track editor — loads a scene with spline data and launches the interactive editor.

use super::common_args::load_scene;
use anyhow::{Context, Result};
use flint_geometry::spline_file::SplineFile;
use flint_viewer::spline_editor::{ControlPoint, SplineEditorConfig};
use std::path::Path;

#[derive(clap::Args)]
pub struct EditArgs {
    /// Path to scene file
    pub scene: String,

    /// Schema directories, later ones overriding earlier (repeatable).
    /// Without it: the project's flint.toml `schemas`, else schemas/ in the
    /// working directory, beside the scene and one level up
    #[arg(long, action = clap::ArgAction::Append)]
    pub schemas: Vec<String>,
}

pub fn run(args: EditArgs) -> Result<()> {
    let window = flint_viewer::app::ViewerWindow::default();
    flint_viewer::host::run(editor(args, window)?, window.host_options())
}

/// The track editor on the scene's first spline, for the editor host
/// (#712). `window` carries `--no-grid` (#423); the host its size.
pub fn editor(
    args: EditArgs,
    window: flint_viewer::app::ViewerWindow,
) -> Result<flint_viewer::app::ViewerApp> {
    // The one resolver (ADR 0114): --schemas, else the manifest, else discovery
    let (registry, schema_dirs) =
        super::common_args::load_schemas(Some(&args.scene), &args.schemas)?;
    super::common_args::warn_dropped_schemas(&schema_dirs);
    if schema_dirs.dirs.is_empty() {
        tracing::warn!(target: "viewer", "No schemas directories found");
    }

    // Load scene; the viewer says its load summary once it is up (#1164)
    let (world, _) = load_scene(&args.scene, &registry)?;

    // Find the first entity with a `spline` component
    let scene_dir = Path::new(&args.scene)
        .parent()
        .unwrap_or_else(|| Path::new("."));

    let mut spline_file_path: Option<String> = None;
    let mut spline_name = String::from("Track");

    for entity in world.all_entities() {
        let spline_file = world
            .get_components(entity.id)
            .and_then(|c| c.get("spline").cloned())
            .and_then(|s| s.get("file").and_then(|v| v.as_str().map(String::from)));

        if let Some(file_rel) = spline_file {
            // A path found by the project's one search (`AssetKind::Files`)
            let full_path = flint_core::project::Project::for_scene(Path::new(&args.scene))
                .file_or_beside("spline file", &file_rel, scene_dir);

            if full_path.exists() {
                spline_file_path = Some(full_path.to_string_lossy().to_string());
                // Try to get a name from the entity
                spline_name = entity.name.clone();
                tracing::info!(
                    target: "viewer",
                    "Found spline: {} -> {}",
                    entity.name,
                    full_path.display()
                );
                break;
            } else {
                tracing::warn!("Spline file not found: {}", full_path.display());
            }
        }
    }

    let spline_path =
        spline_file_path.context("No entity with a `spline` component found in the scene")?;

    // The file as the renderer reads it (#1441): the points with their
    // gaps and attributes, which the track is swept along while edited, so
    // the editor's path and the drawn one are one reading
    let file = SplineFile::read(Path::new(&spline_path)).map_err(anyhow::Error::msg)?;
    // `[spline] name`, which only the editor's save keeps
    let name = std::fs::read_to_string(&spline_path)
        .ok()
        .and_then(|text| toml::from_str::<toml::Value>(&text).ok())
        .and_then(|v| v.get("spline")?.get("name")?.as_str().map(String::from))
        .unwrap_or_else(|| spline_name.clone());

    tracing::info!(
        target: "viewer",
        "Loaded {} control points from {} (closed={}, spacing={})",
        file.control_points.len(),
        spline_path,
        file.closed,
        file.spacing
    );

    // Build editor config
    let editor_config = SplineEditorConfig {
        control_points: ControlPoint::of_file(&file),
        closed: file.closed,
        spacing: file.spacing,
        name,
        file_path: spline_path,
        entity: spline_name,
    };

    // Launch viewer in editor mode with file watching enabled
    flint_viewer::app::track_editor(&args.scene, true, &args.schemas, editor_config, window)
}
