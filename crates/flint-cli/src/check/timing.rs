//! Where a pre-flight's time went (#1402): `flint check --load-report`.
//!
//! The player's load report (`flint_core::load_report`, #1092) times a
//! load's stages: models, textures, pipelines, `on_init`. A check does none
//! of those, so its table would read empty. This one times the check's own
//! passes instead, and names the slowest scenes and scripts: it answers
//! "why is my pre-flight slow", where `flint render --load-report` answers
//! "why is my load slow".
//!
//! Recording is per thread and off unless [`begin`] was called, so a
//! [`span`] costs a thread-local read when nobody listens. A pass's row is
//! its spans' time **less the spans inside them** (a scene's first user
//! style compiles inside its parse, and is counted once, as `styles`), so
//! the rows and `unnamed_ms` add up to `total_ms`.

use serde::Serialize;
use std::cell::RefCell;
use std::time::Instant;

/// How many scenes and scripts the report names, slowest first: as many as
/// the load report's slowest assets (`load_report::SLOWEST`).
pub const SLOWEST: usize = flint_core::load_report::SLOWEST;

/// One of the check's passes. The rows are printed in this order, the
/// order a run makes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pass {
    /// The manifest, the walk over the project's files, its Cargo files,
    /// the packages this flint was built without.
    Project,
    /// The schema directories each scene folder resolves, and their
    /// constraint files.
    Schemas,
    /// A scene read, parsed, its prefabs expanded and held to the schemas
    /// (`flint_scene::diagnose`).
    Parse,
    /// The scene built into a world, as the player builds it.
    Build,
    /// Inline particle emitters and every particle effect file.
    Effects,
    /// The procgen specs behind a model or texture.
    Specs,
    /// What packages check of a scene beyond its schemas.
    Packages,
    /// The assets a scene names, through the resolver; the input config.
    Assets,
    /// User styles loaded and compiled, `[post_process.styles]`, the looks.
    Styles,
    /// `[wooze]`, `[living.species]`, `[field.<name>]`.
    Tables,
    /// The constraints, evaluated over each world.
    Constraints,
    /// Every file named by path, and every UI document.
    References,
    /// Each scene's scripts found: its world loaded again, so a prefab's
    /// count, and each `script.source` resolved.
    ScriptSearch,
    /// The script API built, the scripts compiled and held to it.
    Scripts,
}

impl Pass {
    pub const ALL: [Pass; 14] = [
        Pass::Project,
        Pass::Schemas,
        Pass::Parse,
        Pass::Build,
        Pass::Effects,
        Pass::Specs,
        Pass::Packages,
        Pass::Assets,
        Pass::Styles,
        Pass::Tables,
        Pass::Constraints,
        Pass::References,
        Pass::ScriptSearch,
        Pass::Scripts,
    ];

    /// The row's name in the table and the JSON.
    pub fn label(self) -> &'static str {
        match self {
            Pass::Project => "project",
            Pass::Schemas => "schemas",
            Pass::Parse => "parse + diagnose",
            Pass::Build => "scene build",
            Pass::Effects => "effects",
            Pass::Specs => "procgen specs",
            Pass::Packages => "package checks",
            Pass::Assets => "assets",
            Pass::Styles => "styles + looks",
            Pass::Tables => "tables",
            Pass::Constraints => "constraints",
            Pass::References => "references",
            Pass::ScriptSearch => "script search",
            Pass::Scripts => "scripts",
        }
    }
}

/// One pass's row: its own time and how many spans it had.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PassRow {
    pub pass: &'static str,
    pub ms: f64,
    pub count: usize,
}

/// A scene or a script and the time it took.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Timed {
    pub name: String,
    pub ms: f64,
}

/// One run's times. `flint check --json --load-report` carries it as
/// `load`, beside the diagnostics.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CheckTimes {
    /// `check`, so a reader of both kinds of `load` can tell them apart.
    pub kind: &'static str,
    /// What was checked, as it was named on the command line.
    pub name: String,
    pub total_ms: f64,
    /// The passes that ran, in [`Pass::ALL`]'s order.
    pub passes: Vec<PassRow>,
    /// The time no pass names: the loop itself, the report's assembly.
    pub unnamed_ms: f64,
    /// The slowest scenes, by their whole time (their schemas included the
    /// first time a folder is seen).
    pub slowest_scenes: Vec<Timed>,
    /// The slowest scripts: each one's read, compile and check.
    pub slowest_scripts: Vec<Timed>,
}

impl CheckTimes {
    /// The text `--load-report` prints after the report.
    pub fn table(&self) -> String {
        use std::fmt::Write;
        let mut out = format!("check {}: {:.1} ms\n", self.name, self.total_ms);
        let share = |ms: f64| {
            if self.total_ms > 0.0 {
                100.0 * ms / self.total_ms
            } else {
                0.0
            }
        };
        let width = self
            .passes
            .iter()
            .map(|r| r.pass.len())
            .chain(["not named".len()])
            .max()
            .unwrap_or(9);
        let _ = writeln!(
            out,
            "  {:<width$} {:>9} {:>7} {:>6}",
            "pass", "ms", "share", "count"
        );
        for row in &self.passes {
            let _ = writeln!(
                out,
                "  {:<width$} {:>9.1} {:>6.1}% {:>6}",
                row.pass,
                row.ms,
                share(row.ms),
                row.count
            );
        }
        let _ = writeln!(
            out,
            "  {:<width$} {:>9.1} {:>6.1}%",
            "not named",
            self.unnamed_ms,
            share(self.unnamed_ms)
        );
        for (word, list) in [
            ("scenes", &self.slowest_scenes),
            ("scripts", &self.slowest_scripts),
        ] {
            let lead = format!("slowest {word}:");
            if list.is_empty() {
                let _ = writeln!(out, "  {lead} none");
            }
            for (i, timed) in list.iter().enumerate() {
                let lead = if i == 0 { lead.as_str() } else { "" };
                let _ = writeln!(out, "  {lead:<16} {:>8.1} ms  {}", timed.ms, timed.name);
            }
        }
        out.pop();
        out
    }
}

struct Recording {
    name: String,
    began: Instant,
    /// Each pass's own time and count, by `Pass as usize`.
    rows: [(f64, usize); Pass::ALL.len()],
    /// The open spans' children's time, innermost last.
    open: Vec<f64>,
    scenes: Vec<Timed>,
    scripts: Vec<Timed>,
}

thread_local! {
    static RECORDING: RefCell<Option<Recording>> = const { RefCell::new(None) };
}

/// Start recording this thread's check, named `name`. A recording already
/// open is dropped.
pub fn begin(name: impl Into<String>) {
    RECORDING.with(|r| {
        *r.borrow_mut() = Some(Recording {
            name: name.into(),
            began: Instant::now(),
            rows: [(0.0, 0); Pass::ALL.len()],
            open: Vec::new(),
            scenes: Vec::new(),
            scripts: Vec::new(),
        })
    });
}

/// Whether [`begin`] has been called and [`finish`] not yet.
pub fn recording() -> bool {
    RECORDING.with(|r| r.borrow().is_some())
}

/// End the recording: its times, or `None` when nothing was recording.
pub fn finish() -> Option<CheckTimes> {
    let rec = RECORDING.with(|r| r.borrow_mut().take())?;
    let total_ms = ms_since(rec.began);
    let passes: Vec<PassRow> = Pass::ALL
        .iter()
        .zip(rec.rows)
        .filter(|(_, (_, count))| *count > 0)
        .map(|(pass, (ms, count))| PassRow {
            pass: pass.label(),
            ms,
            count,
        })
        .collect();
    let named: f64 = passes.iter().map(|r| r.ms).sum();
    Some(CheckTimes {
        kind: "check",
        name: rec.name,
        total_ms,
        passes,
        unnamed_ms: (total_ms - named).max(0.0),
        slowest_scenes: slowest(rec.scenes),
        slowest_scripts: slowest(rec.scripts),
    })
}

fn ms_since(began: Instant) -> f64 {
    began.elapsed().as_secs_f64() * 1000.0
}

/// The [`SLOWEST`] of `list`, slowest first (a tie by name, so a report
/// reads the same each run).
fn slowest(mut list: Vec<Timed>) -> Vec<Timed> {
    list.sort_by(|a, b| b.ms.total_cmp(&a.ms).then_with(|| a.name.cmp(&b.name)));
    list.truncate(SLOWEST);
    list
}

/// An open span of one pass, closed when dropped. Inert when nothing is
/// recording.
#[must_use = "a span times until it is dropped"]
pub struct Span(Option<(Pass, Instant)>);

/// Time `pass` until the returned span drops.
pub fn span(pass: Pass) -> Span {
    let open = RECORDING.with(|r| {
        let mut r = r.borrow_mut();
        let rec = r.as_mut()?;
        rec.open.push(0.0);
        Some(())
    });
    Span(open.map(|()| (pass, Instant::now())))
}

/// `work`, timed as `pass`.
pub fn timed<R>(pass: Pass, work: impl FnOnce() -> R) -> R {
    let _span = span(pass);
    work()
}

impl Drop for Span {
    fn drop(&mut self) {
        let Some((pass, began)) = self.0.take() else {
            return;
        };
        let ms = ms_since(began);
        RECORDING.with(|r| {
            let mut r = r.borrow_mut();
            let Some(rec) = r.as_mut() else {
                return;
            };
            let inside = rec.open.pop().unwrap_or(0.0);
            let row = &mut rec.rows[pass as usize];
            row.0 += (ms - inside).max(0.0);
            row.1 += 1;
            if let Some(parent) = rec.open.last_mut() {
                *parent += ms;
            }
        });
    }
}

/// A scene's whole time, for the slowest scenes.
pub fn scene(name: impl Into<String>, ms: f64) {
    RECORDING.with(|r| {
        if let Some(rec) = r.borrow_mut().as_mut() {
            rec.scenes.push(Timed {
                name: name.into(),
                ms,
            });
        }
    });
}

/// Each script's time, for the slowest scripts.
pub fn scripts(timed: impl IntoIterator<Item = (String, f64)>) {
    RECORDING.with(|r| {
        if let Some(rec) = r.borrow_mut().as_mut() {
            rec.scripts
                .extend(timed.into_iter().map(|(name, ms)| Timed { name, ms }));
        }
    });
}

/// When a scene started, if anything is recording.
pub fn scene_clock() -> Option<Instant> {
    recording().then(Instant::now)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spin(ms: u64) {
        let until = Instant::now() + std::time::Duration::from_millis(ms);
        while Instant::now() < until {}
    }

    #[test]
    fn nothing_records_until_begin() {
        finish();
        drop(span(Pass::Parse));
        scene("a", 1.0);
        assert!(!recording());
        assert!(finish().is_none());
    }

    #[test]
    fn a_span_inside_another_counts_once() {
        begin("here");
        {
            let _parse = span(Pass::Parse);
            spin(4);
            timed(Pass::Styles, || spin(8));
        }
        let times = finish().unwrap();
        let row = |label| times.passes.iter().find(|r| r.pass == label).unwrap();
        let (parse, styles) = (row("parse + diagnose"), row("styles + looks"));
        assert_eq!((parse.count, styles.count), (1, 1));
        assert!(styles.ms >= 8.0, "{times:?}");
        // The parse's own time leaves the styles out
        assert!(parse.ms < styles.ms, "{times:?}");
        let named: f64 = times.passes.iter().map(|r| r.ms).sum();
        assert!((named + times.unnamed_ms - times.total_ms).abs() < 1e-6);
        // A pass that didn't run has no row
        assert_eq!(times.passes.len(), 2);
    }

    #[test]
    fn the_slowest_are_named_slowest_first() {
        begin("here");
        for (i, ms) in [3.0, 9.0, 1.0, 7.0, 5.0, 8.0].into_iter().enumerate() {
            scene(format!("s{i}"), ms);
        }
        scripts([("b.rhai".to_string(), 2.0), ("a.rhai".to_string(), 2.0)]);
        let times = finish().unwrap();
        let names: Vec<&str> = times
            .slowest_scenes
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        assert_eq!(names, ["s1", "s5", "s3", "s4", "s0"]);
        assert_eq!(times.slowest_scripts[0].name, "a.rhai");
        let table = times.table();
        assert!(table.starts_with("check here: "), "{table}");
        assert!(table.contains("slowest scenes:"), "{table}");
        assert!(table.contains("slowest scripts:"), "{table}");
    }
}
