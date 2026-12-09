//! `flint style list` (#416): what a scene can switch on, built-in and its
//! own. The user-styles package adds `new`, `check` and `prelude` under
//! `style` (#1929: `flint_user_styles::cli`), so a flint without it lists
//! styles and names the package for the rest.

use anyhow::Result;
use clap::{Args, Subcommand};
use flint_render::stylize::catalog;
use std::path::{Path, PathBuf};

#[derive(Subcommand)]
pub enum StyleCommands {
    /// List every style a scene can use, built-in and its own (the same
    /// list as `flint render --list-styles`)
    List(ListArgs),
}

#[derive(Args)]
pub struct ListArgs {
    /// A scene (or the folder holding it) whose styles/ to include (the
    /// global --json prints the list as JSON)
    pub scene: Option<PathBuf>,
}

pub fn run(cmd: StyleCommands) -> Result<()> {
    match cmd {
        StyleCommands::List(args) => list(args),
    }
}

fn list(args: ListArgs) -> Result<()> {
    let scene_dir: Option<&Path> = args.scene.as_deref().map(|p| {
        if p.is_dir() {
            p
        } else {
            p.parent()
                .filter(|d| !d.as_os_str().is_empty())
                .unwrap_or(Path::new("."))
        }
    });
    // The styles and choices a scene there sees, by its project's one
    // asset search (ADR 0114); with no scene, the working directory's
    let assets = flint_core::project::AssetScope::for_dir(scene_dir.unwrap_or(Path::new(".")));
    let mut styles = crate::base_styles();
    if scene_dir.is_some() {
        for message in styles.load_for(&assets) {
            eprintln!("warning: {message}");
        }
    }
    if crate::output::json() {
        crate::output::document(&serde_json::to_value(catalog::catalog_in(
            &styles, &assets,
        ))?);
    } else {
        print!("{}", catalog::catalog_text_in(&styles, &assets));
    }
    Ok(())
}
