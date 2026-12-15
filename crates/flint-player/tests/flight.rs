//! #2346's done-when, as `flint playtest` runs it: the flight package's
//! example, Pillar Sea, flown by its input script (a loop with W held 4 s,
//! then a roll with E held 2 s) and judged by its referee, which re-does
//! the model's sum step by step and fails the run if the craft ends more
//! than 5 cm from where the maths says, drifts off its line, isn't level
//! after the roll, touches anything, or the scripted wingman (which flies
//! with `flight_steer_toward`) falls more than 20 m behind.
//!
//! It plays through `flint_player::playtest`, the player's own frame loop,
//! at its default 1/60 s frames: the referee advances its sum by whole fixed
//! steps a frame. The craft is the `flight` package's crate, which the
//! launcher lists, so the test asks the run's registry for it and passes
//! over a build without it.
//!
//! Measured (2026-12-14): the craft ends 0.6 mm from the sum after the loop
//! (34 m high at its top) and the roll, the wingman at most 13.1 m off.

use flint_player::{playtest, PlaytestOptions};
use std::path::PathBuf;

#[test]
fn the_example_flies_a_loop_and_a_roll_and_ends_where_the_maths_says() {
    if !flint_player::packages::registry().has("flight") {
        eprintln!("skipped: this build's launcher has no flight package");
        return;
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let example = root.join("packages/flight/examples/pillar_sea");
    let mut options = PlaytestOptions::new(
        example
            .join("pillar_sea.scene.toml")
            .to_string_lossy()
            .into_owned(),
    );
    options.schemas = vec![root.join("schemas").to_string_lossy().into_owned()];
    options.input_script = Some(
        example
            .join("playtests/loop_and_roll.input")
            .to_string_lossy()
            .into_owned(),
    );
    options.test_scripts = vec![example.join("playtests/referee.rhai")];
    options.timeout = Some(20.0);
    let report = playtest(&options);
    assert!(
        report.passed,
        "the referee passes the flight: {:#?}",
        report.failures
    );
}
