//! The command surface (#709): `flint --help` lists the general tools plus
//! `music` and `goldens`; the six old music commands and `spike-rumble`
//! are unknown (#1141, after a release as aliases); the rumble spike is an
//! example.

use std::process::{Command, Output};

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

fn flint(args: &[&str]) -> Output {
    Command::new(FLINT).args(args).output().expect("run flint")
}

/// The command names a `--help` lists under `Commands:`.
fn commands(help: &str) -> Vec<String> {
    help.lines()
        .skip_while(|l| !l.starts_with("Commands:"))
        .skip(1)
        .take_while(|l| l.starts_with("  "))
        .filter_map(|l| l.split_whitespace().next().map(str::to_string))
        .filter(|c| c != "help")
        .collect()
}

#[test]
fn top_level_help_lists_the_general_tools_plus_music_and_goldens() {
    let out = flint(&["--help"]);
    assert!(out.status.success());
    let listed = commands(&String::from_utf8_lossy(&out.stdout));
    // `music` is the music package's extension (#1555), listed after the
    // engine's own commands, as every extension is
    assert_eq!(
        listed,
        [
            "init", "entity", "scene", "query", "schema", "script", "edit", "validate", "check",
            "frame", "profile", "examples", "describe", "env", "bundle", "export", "goldens",
            "prefab", "asset", "package", "build", "play", "playtest", "capture", "gen", "render",
            "dxc", "style", "music",
        ],
        "a new top-level command belongs here only if it is a general tool"
    );
}

/// Music's own three. `calibrate` and `chart play|replay` are the rhythm
/// package's, which lives in chrischaps/flint-rhythm (#2175): a game that
/// lists it builds a flint with them under `music`, and its tests hold them.
#[test]
fn music_holds_its_three_tools() {
    let music = flint(&["music", "--help"]);
    assert!(music.status.success());
    assert_eq!(
        commands(&String::from_utf8_lossy(&music.stdout)),
        ["validate", "play", "render"]
    );
}

/// #1141: the old names ran for one release after #709 and are gone. Each
/// is an unknown command, `--help` after it included, and a goldens
/// manifest after `render-suite` (#327's spelling) is no exception.
#[test]
fn the_old_names_are_unknown_commands() {
    for old in [
        &["validate-suite", "--help"][..],
        &["play-suite", "--help"],
        &["render-suite", "--help"],
        &["render-suite", "s.goldens.toml"],
        &["calibrate", "--help"],
        &["play-chart", "--help"],
        &["replay-chart", "--help"],
        &["spike-rumble", "--help"],
    ] {
        let out = flint(old);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{old:?} still runs");
        assert!(
            err.contains(&format!("unrecognized subcommand '{}'", old[0])),
            "{old:?}: {err}"
        );
    }
    // The spike lives on as an example program of flint-input-capture,
    // in chrischaps/flint-rhythm since #2175
}
