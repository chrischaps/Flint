//! The stage-to-phase table (`perf::STAGE_PHASES`, #2260) held to the
//! frame: a subsystem that notes each stage it hears, beside every perf
//! mark, in one journal. A stage's calls are counted in the phase of the
//! first mark after them, as the frame history counts time. A `run_stage`
//! call or a `phase_done` in `game_core::step` that moves across a mark,
//! or a host mark in `frame.rs` (the clock's, the sync's) that moves, fails
//! here until the table moves with it.

use super::perf::{Phase, STAGE_PHASES};
use super::scene_entry::SceneEntry;
use super::subsystem::{FixedCtx, FrameCtx, StageCtx, Subsystem};
use super::PlayerApp;
use flint_core::project::{SchemaDirs, SchemaSource};
use flint_core::vfs::{self, MemorySource};
use flint_package::{Stage, StepStage};
use flint_render::FrameInputs;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Heard {
    Stage(Stage),
    Mark(Phase),
}

thread_local! {
    /// What this test's thread heard; `None` while no test listens.
    static JOURNAL: RefCell<Option<Vec<Heard>>> = const { RefCell::new(None) };
}

fn heard(what: Heard) {
    JOURNAL.with(|j| {
        if let Some(journal) = j.borrow_mut().as_mut() {
            journal.push(what);
        }
    });
}

/// `PerfRecorder::mark`'s note to the journal.
pub(super) fn heard_mark(phase: Phase) {
    heard(Heard::Mark(phase));
}

fn listen() {
    JOURNAL.with(|j| *j.borrow_mut() = Some(Vec::new()));
}

fn take() -> Vec<Heard> {
    JOURNAL.with(|j| j.borrow_mut().replace(Vec::new()).unwrap_or_default())
}

/// Says each stage it hears, through every hook a stage is heard by.
struct Probe;

impl Subsystem for Probe {
    fn name(&self) -> &'static str {
        "stage probe"
    }
    fn update(&mut self, stage: Stage, _ctx: &mut StageCtx) {
        heard(Heard::Stage(stage));
    }
    fn step(&mut self, _stage: StepStage, _ctx: &mut FixedCtx) {
        heard(Heard::Stage(Stage::FixedStep));
    }
    fn frame_inputs<'s>(&'s self, _ctx: &FrameCtx, _inputs: &mut FrameInputs<'s>) {
        heard(Heard::Stage(Stage::PreRender));
    }
}

/// Each stage heard, with the phases its calls were counted in: the first
/// mark after each call. A call with no mark after it says `None`.
fn counted_in(journal: &[Heard]) -> BTreeMap<&'static str, BTreeSet<Option<&'static str>>> {
    let mut out: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    for (i, h) in journal.iter().enumerate() {
        if let Heard::Stage(stage) = h {
            let phase = journal[i..].iter().find_map(|h| match h {
                Heard::Mark(p) => Some(p.label()),
                Heard::Stage(_) => None,
            });
            out.entry(stage.label()).or_default().insert(phase);
        }
    }
    out
}

const SCENE: &str = "game/scenes/s.scene.toml";

fn game() -> MemorySource {
    let mut files = MemorySource::new();
    files.insert("game/flint.toml", "");
    files.insert(SCENE, "[scene]\nname = \"S\"\n");
    files
}

/// The player in the scene, headless, with the probe; `gpu` draws its
/// frames offscreen as a rendered playtest does.
fn started(gpu: Option<&'static flint_render::HeadlessContext>) -> PlayerApp {
    let registry = flint_schema::SchemaRegistry::new();
    let (world, file) = flint_scene::load_scene(SCENE, &registry).expect("the scene loads");
    let mut app = PlayerApp::new(world, SCENE.into(), false, None, None);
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
    // A quarter second a frame: the fixed steps run every frame
    app.core.clock.frame_step = Some(0.25);
    if let Some(gpu) = gpu {
        app.use_offscreen(gpu);
    }
    app.enter_scene(SceneEntry::Start)
        .expect("the scene starts");
    app.core.subsystems.push(Box::new(Probe));
    app
}

/// The player's frame, stage by stage, lands in the table's phases: every
/// stage `update` hears and the fixed step, each counted in exactly the
/// one phase the table gives it.
#[test]
fn each_stage_is_counted_in_the_phase_the_table_gives_it() {
    vfs::scoped(Arc::new(game()), || {
        let mut app = started(None);
        app.tick();
        listen();
        app.tick();
        app.tick();
        let found = counted_in(&take());

        let mut heard_stages: Vec<Stage> = Stage::UPDATES.to_vec();
        heard_stages.push(Stage::FixedStep);
        for stage in heard_stages {
            let want: BTreeSet<Option<&str>> = Phase::of_stage(stage)
                .iter()
                .map(|p| Some(p.label()))
                .collect();
            assert_eq!(
                found.get(stage.label()),
                Some(&want),
                "stage `{}` is counted in {:?}; STAGE_PHASES says {:?}",
                stage.label(),
                found.get(stage.label()),
                want
            );
        }
    });
}

/// `pre_render`'s `frame_inputs` is called in the renderer's sync, so it
/// is counted in `sync`, the first of its two phases (`post_encode`, the
/// second, comes after the scene's encode, inside the window's `render`
/// mark). Needs a GPU; passes over without one.
#[test]
fn pre_renders_frame_inputs_are_counted_in_sync() {
    let Ok(gpu) = super::offscreen::lend(64, 64) else {
        eprintln!("no GPU: pre_render's frame_inputs isn't checked");
        return;
    };
    vfs::scoped(Arc::new(game()), || {
        let mut app = started(Some(gpu));
        app.tick();
        listen();
        app.tick();
        let found = counted_in(&take());
        assert_eq!(Phase::of_stage(Stage::PreRender)[0], Phase::Sync);
        assert_eq!(
            found.get("pre_render"),
            Some(&BTreeSet::from([Some(Phase::Sync.label())])),
            "{found:?}"
        );
    });
    super::offscreen::give_back(gpu);
}

/// The table is whole and in the frame's order: every stage once, in
/// `Stage::ALL`'s order, its phases never going back.
#[test]
fn the_table_has_every_stage_in_order_and_its_phases_go_forward() {
    let stages: Vec<Stage> = STAGE_PHASES.iter().map(|(s, _)| *s).collect();
    assert_eq!(stages, Stage::ALL);
    let at = |p: Phase| Phase::ALL.iter().position(|x| *x == p).unwrap();
    let mut last = 0;
    for (stage, phases) in STAGE_PHASES {
        assert!(!phases.is_empty(), "{stage:?}");
        for p in phases {
            assert!(at(*p) >= last, "{stage:?} goes back to {p:?}");
            last = at(*p);
            assert!(!p.is_wait(), "{stage:?} is counted in a wait");
        }
    }
}

/// The names that mislead, as the issue found them: a subsystem at
/// `scripts` is timed under `physics`, at `physics` under `script ui`, at
/// `script_ui` under `anim/fx`.
#[test]
fn the_misleading_names_are_the_tables() {
    let first = |s: Stage| Phase::of_stage(s)[0].label();
    assert_eq!(first(Stage::Scripts), "physics");
    assert_eq!(first(Stage::Physics), "script ui");
    assert_eq!(first(Stage::ScriptUi), "anim/fx");
    assert!(!Phase::Scripts.doc().is_empty());
}
