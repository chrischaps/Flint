#![allow(clippy::disallowed_methods)] // reads back the log the run wrote to the disk
//! #2259: each subsystem's work at each stage, timed on its own. A test
//! subsystem stalls 150 ms at `Stage::Sound` once, played headless on a
//! stepped clock: the hitch's log line names it and its stage, the perf
//! report's `cpu.subsystems` has its row in the phase the stage ran in,
//! and a recording trace has its scope inside the stage's `subsystems`
//! scope. The stall is 150 ms and the detector's floor 60, as in
//! `hitch_log_tests`, so a busy machine's own hiccups don't count.

use super::perf::Phase;
use super::perf_report::RunTotals;
use super::scene_entry::SceneEntry;
use super::subsystem::{Stage, StageCtx, Subsystem};
use super::PlayerApp;
use flint_core::project::{SchemaDirs, SchemaSource};
use flint_core::vfs::{self, MemorySource};
use std::sync::Arc;

const STEP: f64 = 1.0 / 60.0;
const PATH: &str = "game/scenes/a.scene.toml";

/// Stalls 150 ms at `Stage::Sound` on the frame game time crosses `at`,
/// and does nothing elsewhere.
struct Stall {
    at: f64,
}

impl Subsystem for Stall {
    fn name(&self) -> &'static str {
        "stall"
    }

    fn update(&mut self, stage: Stage, ctx: &mut StageCtx) {
        let (t, dt) = (ctx.clock.total_time, ctx.clock.delta_time);
        if stage == Stage::Sound && t - dt < self.at && t >= self.at {
            let start = std::time::Instant::now();
            while start.elapsed().as_secs_f64() < 0.15 {}
        }
    }
}

fn game() -> MemorySource {
    let mut files = MemorySource::new();
    files.insert("game/flint.toml", "");
    files.insert(PATH, "[scene]\nname = \"A\"\n");
    files
}

fn started() -> PlayerApp {
    let registry = flint_schema::SchemaRegistry::new();
    let (world, file) = flint_scene::load_scene(PATH, &registry).expect("the scene loads");
    let mut app = PlayerApp::new(world, PATH.into(), false, None, None);
    app.apply_scene_settings(&file);
    app.set_schemas(
        registry,
        SchemaDirs {
            dirs: Vec::new(),
            source: SchemaSource::Flags,
            dropped: Vec::new(),
            packages: None,
        },
    );
    app.enter_scene(SceneEntry::Start)
        .expect("the scene starts");
    app.core.clock.frame_step = Some(STEP);
    app.stats.hitches.thresholds.floor_ms = 60.0;
    app
}

fn log_path(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "flint-subsystem-timing-{}-{name}.jsonl",
        std::process::id()
    ))
}

#[test]
fn a_subsystems_stall_is_named_with_its_stage_and_has_its_row() {
    let log = log_path("stall");
    vfs::scoped(Arc::new(game()), || {
        let mut app = started();
        app.core.subsystems.push(Box::new(Stall { at: 3.01 }));
        // As `--hitch-log` does: the history on, scripts and subsystems timed
        app.log_hitches_to(&log).expect("the log opens");
        while app.core.clock.total_time < 3.5 {
            app.tick();
        }
        app.print_exit_report();

        // The hitch's line names the subsystem and its stage
        let text = std::fs::read_to_string(&log).unwrap();
        let line = text
            .lines()
            .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
            .find(|l| l["subsystem_ms"].as_f64().is_some_and(|ms| ms >= 150.0))
            .unwrap_or_else(|| panic!("a line naming the stall: {text}"));
        assert_eq!(line["subsystem"], "stall", "{line}");
        assert_eq!(line["stage"], "sound", "{line}");
        assert_eq!(line["phase"], "anim/fx", "{line}");
        assert!(
            line["subsystem_grew_ms"].as_f64().unwrap() >= 140.0,
            "{line}"
        );
        let cause = line["cause"].as_str().unwrap();
        assert!(cause.starts_with("subsystem stall at sound "), "{line}");

        // The run's totals have its row, in the phase `sound` ran in
        let history = &app.stats.perf;
        let mut totals = RunTotals::default();
        totals.add_closed(history, 0.0, |_| false);
        let cpu = totals.cpu(history.script_names(), history.subsystem_keys());
        let row = cpu
            .subsystems
            .iter()
            .find(|r| r.name == "stall" && r.stage == "sound")
            .unwrap_or_else(|| panic!("a row: {:?}", cpu.subsystems));
        assert_eq!(row.phase, Phase::AnimFx.label());
        assert!(row.max_ms >= 150.0, "{row:?}");
        // A phase's rows are part of it: never more than the phase took
        for phase in Phase::ALL {
            let rows: f64 = cpu
                .subsystems
                .iter()
                .filter(|r| r.phase == phase.label())
                .map(|r| r.mean_ms)
                .sum();
            let took = cpu
                .phases
                .iter()
                .find(|p| p.name == phase.label())
                .unwrap()
                .mean_ms;
            assert!(rows <= took + 1e-6, "{phase:?}: {rows} of {took}");
        }
        // Nothing under the floor is a row
        assert!(cpu.subsystems.iter().all(|r| r.max_ms >= 0.001));
    });
    let _ = std::fs::remove_file(&log);
}

#[test]
fn with_timing_off_nothing_is_timed() {
    vfs::scoped(Arc::new(game()), || {
        let mut app = started();
        app.core.subsystems.push(Box::new(Stall { at: 100.0 }));
        app.stats.perf.always_on = true;
        for _ in 0..5 {
            app.tick();
        }
        assert!(!app.core.subsystems.timing());
        assert!(app.stats.perf.subsystem_keys().is_empty());
        assert!(app
            .stats
            .perf
            .frames()
            .iter()
            .all(|f| f.subsystems.is_empty()));
    });
}

/// The recorder's half: under each stage's `subsystems` scope, one scope
/// for each subsystem, named by it.
#[test]
fn a_trace_holds_each_subsystem_inside_its_stages_scope() {
    use flint_core::profile::{self, TakenDetail};
    let _turn = super::trace::recorder_test_turn();
    vfs::scoped(Arc::new(game()), || {
        let mut app = started();
        app.core.subsystems.push(Box::new(Stall { at: 0.05 }));
        profile::set_recording(true);
        for _ in 0..6 {
            app.tick();
            profile::finish_frame();
        }
        profile::set_recording(false);
        let me = std::thread::current();
        let name = me.name().unwrap_or_default();
        let scopes: Vec<profile::TakenScope> = profile::snapshot(None)
            .into_iter()
            .filter(|t| t.thread == name)
            .flat_map(|t| t.scopes)
            .collect();
        let sound = scopes
            .iter()
            .find(|s| {
                s.name == "subsystems"
                    && s.detail == Some(TakenDetail::Text("sound".into()))
                    && s.dur_ns >= 150_000_000
            })
            .expect("the stalled frame's sound stage");
        let inside: Vec<&profile::TakenScope> = scopes
            .iter()
            .filter(|s| {
                s.depth == sound.depth + 1
                    && s.start_ns >= sound.start_ns
                    && s.start_ns + s.dur_ns <= sound.start_ns + sound.dur_ns
            })
            .collect();
        let stall = inside
            .iter()
            .find(|s| s.name == "stall")
            .unwrap_or_else(|| panic!("the stall inside: {inside:?}"));
        assert!(stall.dur_ns >= 150_000_000);
        // Every subsystem the scene has, once each
        let names: Vec<&str> = inside.iter().map(|s| s.name).collect();
        for n in app.core.subsystems.names() {
            assert_eq!(
                names.iter().filter(|&&m| m == n).count(),
                1,
                "{n}: {names:?}"
            );
        }
    });
}
