### `flint play --help` and `flint-player --help` open with the player's own line again (#2140)
**Package.** engine
**What changed.** A package's flag group no longer renames the command it joins. clap made a documented `clap::Args` group's doc comment the command's description, so in a build with the living package `flint play --help` (and `flint --help`'s line for `play`) read living's `--compare` notes. `Registry::player_args` groups and `CliExtension::flags` groups now leave the command's `about` and `long_about` as they were; `flint_package::cli::flags::join` is that rule, for a host that adds a group by hand.
**What to do.** Nothing. A package's group may keep its doc comment.
