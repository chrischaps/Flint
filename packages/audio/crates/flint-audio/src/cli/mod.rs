//! The audio package's part of the `flint` command line (#2078): what
//! `flint check` and `flint validate` hold a scene's buses to ([`check`]),
//! on the kernel's `SceneChecks` point. No command of its own.

pub mod check;

use flint_package::cli::{CliExtension, Points, SceneChecks};

/// What the CLI launcher lists for the audio package
/// (`packages/audio/package.toml`'s `[rust] cli`).
pub fn extensions() -> Vec<Box<dyn CliExtension>> {
    vec![Box::new(Audio)]
}

struct Audio;

impl CliExtension for Audio {
    fn commands(&self) -> Vec<clap::Command> {
        Vec::new()
    }

    fn run(&mut self, _matches: &clap::ArgMatches) -> anyhow::Result<()> {
        unreachable!("the audio package adds no command of its own")
    }

    fn register(&self, points: &mut Points) {
        points
            .get_or_insert_default::<SceneChecks>()
            .0
            .push(("audio", check::check));
    }
}
