//! `flint describe --book` / `--check-book` (#2260): the book's frame page
//! (`src/architecture/frame.md`) shows the stages against the perf phases
//! from the table the player holds itself to, `flint_player::STAGE_PHASES`,
//! between `<!-- stage-phases:begin -->` and `<!-- stage-phases:end -->`.
//! The rest of the page is the book's prose; only the region is written.

use crate::output;
use anyhow::{bail, Result};
use flint_package::Stage;
use flint_player::{Phase, STAGE_PHASES};
use std::path::Path;

/// The page, under the book's `src/`.
pub const PAGE: &str = "architecture/frame.md";

const BEGIN: &str = "<!-- stage-phases:begin";
const END: &str = "<!-- stage-phases:end -->";

/// `pre_render`'s two calls, in the order of its phases in the table.
const PRE_RENDER_CALLS: [&str; 2] = ["frame_inputs", "post_encode"];

/// The stage's name as the page's tables spell it (`PreScripts`).
fn name(stage: Stage) -> String {
    format!("{stage:?}")
}

/// Each phase with the stages counted in it, a stage whose calls are in
/// two phases named with the call in each.
fn stages_in(phase: Phase) -> Vec<String> {
    STAGE_PHASES
        .iter()
        .flat_map(|(stage, phases)| {
            phases
                .iter()
                .enumerate()
                .filter(move |(_, p)| **p == phase)
                .map(move |(i, _)| match (phases.len(), *stage) {
                    (1, _) => name(*stage),
                    (_, Stage::PreRender) => format!("{} {}", name(*stage), PRE_RENDER_CALLS[i]),
                    _ => format!("{} (part {})", name(*stage), i + 1),
                })
        })
        .collect()
}

/// The region: a diagram of the phases holding their stages, a table of
/// the stages, a table of the phases. LF, ending in a newline.
pub fn region() -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "{BEGIN}: written by `flint describe --book` from `flint_player::STAGE_PHASES`; \
         change the table in Flint, then run it -->\n\n"
    ));
    // The page's own shape (its first diagram): the game's half, then the
    // drawing's, each left to right. The drawing starts at `acquire`.
    let split = Phase::ALL
        .iter()
        .position(|p| *p == Phase::Acquire)
        .unwrap_or(Phase::ALL.len());
    out.push_str("```mermaid\nflowchart TB\n");
    for (name, title, range) in [
        ("tick", "tick: the phases of the game's work", 0..split),
        (
            "render",
            "render: the phases of drawing it",
            split..Phase::ALL.len(),
        ),
    ] {
        out.push_str(&format!(
            "    subgraph {name}[\"{title}\"]\n        direction LR\n"
        ));
        for i in range.clone() {
            let phase = Phase::ALL[i];
            let stages = stages_in(phase);
            let held = if phase.is_wait() {
                "a wait on<br/>the swapchain".to_string()
            } else if stages.is_empty() {
                "no stage".to_string()
            } else {
                stages.join("<br/>")
            };
            out.push_str(&format!(
                "        p{i}[\"{}<br/><br/>{held}\"]\n",
                phase.label()
            ));
        }
        let chain: Vec<String> = range.map(|i| format!("p{i}")).collect();
        out.push_str(&format!("        {}\n    end\n", chain.join(" --> ")));
    }
    out.push_str("    tick --> render\n");
    let of = |wait: bool| -> String {
        Phase::ALL
            .iter()
            .enumerate()
            .filter(|(_, p)| p.is_wait() == wait)
            .map(|(i, _)| format!("p{i}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    out.push_str(&format!("    class {} kernel\n", of(false)));
    out.push_str(&format!("    class {} host\n", of(true)));
    out.push_str("```\n\n");
    out.push_str(
        "<p class=\"diagram-key\"><span class=\"kernel\">the player's work, \
         with the stages timed in it</span><span class=\"host\">a wait on the \
         swapchain</span></p>\n\n",
    );

    out.push_str("| Stage | Its subsystems' time is counted in |\n|---|---|\n");
    for (stage, phases) in STAGE_PHASES {
        let cells: Vec<String> = match (phases.len(), stage) {
            (1, _) => vec![format!("`{}`", phases[0].label())],
            (_, Stage::PreRender) => phases
                .iter()
                .zip(PRE_RENDER_CALLS)
                .map(|(p, call)| format!("`{}` (`{call}`)", p.label()))
                .collect(),
            _ => phases.iter().map(|p| format!("`{}`", p.label())).collect(),
        };
        out.push_str(&format!("| `{}` | {} |\n", name(stage), cells.join(", ")));
    }

    out.push_str("\n| Phase | What the player does in it |\n|---|---|\n");
    for phase in Phase::ALL {
        let wait = if phase.is_wait() { " (a wait)" } else { "" };
        out.push_str(&format!(
            "| `{}`{wait} | {} |\n",
            phase.label(),
            phase.doc().replace('|', "\\|")
        ));
    }
    out.push('\n');
    out.push_str(END);
    out.push('\n');
    out
}

/// `page` with its region written anew; `Err` naming what's missing when
/// it has no region.
pub fn with_region(page: &str) -> Result<String, String> {
    let page = page.replace("\r\n", "\n");
    let start = page
        .find(BEGIN)
        .ok_or_else(|| format!("no `{BEGIN} -->` line: put one where the table goes"))?;
    let end = page[start..]
        .find(END)
        .map(|e| start + e + END.len())
        .ok_or_else(|| format!("a `{BEGIN}` with no `{END}`"))?;
    // The region's own newline is the region's
    let end = if page[end..].starts_with('\n') {
        end + 1
    } else {
        end
    };
    Ok(format!("{}{}{}", &page[..start], region(), &page[end..]))
}

/// Write the region into the book at `dir`, or with `check` say whether it
/// is current, exit 1 when stale.
pub fn run(dir: &Path, check: bool) -> Result<()> {
    if !dir.join("src").is_dir() {
        bail!(
            "{} has no src/: give the book's folder (the one holding book.toml). The book \
             is its own repository (#1753): `git clone {} docs/book` at the engine's root",
            dir.display(),
            crate::commands::script::book::REPO
        );
    }
    let path = dir.join("src").join(PAGE);
    let shown = path.display().to_string().replace('\\', "/");
    let have = std::fs::read_to_string(&path)
        .map_err(|e| anyhow::anyhow!("{shown}: {e}"))?
        .replace("\r\n", "\n");
    let want = with_region(&have).map_err(|e| anyhow::anyhow!("{shown}: {e}"))?;
    if have == want {
        output::say!("{shown}: up to date");
        return Ok(());
    }
    if check {
        eprintln!("{shown} is stale: run `flint describe --book`");
        return Err(output::failed());
    }
    std::fs::write(&path, want)?;
    output::say!("wrote {shown}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_region_has_every_stage_and_phase_once() {
        let r = region();
        assert!(r.starts_with(BEGIN) && r.ends_with(&format!("{END}\n")));
        for stage in Stage::ALL {
            let row = format!("| `{}` |", name(stage));
            assert_eq!(r.matches(&row).count(), 1, "{row}");
        }
        for phase in Phase::ALL {
            assert!(r.contains(&format!("p{}[\"{}<br/>", phase as usize, phase.label())));
        }
        assert!(r.contains("| `Scripts` | `physics` |"), "{r}");
        assert!(
            r.contains("| `PreRender` | `sync` (`frame_inputs`), `render` (`post_encode`) |"),
            "{r}"
        );
        assert!(
            r.contains("physics<br/><br/>Scripts<br/>FixedStep<br/>View"),
            "{r}"
        );
        assert!(r.contains("render<br/><br/>PreRender post_encode"), "{r}");
        assert!(
            r.contains("subgraph render[") && r.contains("tick --> render"),
            "{r}"
        );
        // No backtick or Markdown in a diagram's label (the book's rule)
        let diagram = &r[r.find("```mermaid").unwrap()..r.find("```\n\n").unwrap()];
        assert_eq!(
            diagram.matches('`').count(),
            3,
            "only the fence's: {diagram}"
        );
    }

    #[test]
    fn pre_render_names_a_call_for_each_of_its_phases() {
        assert_eq!(
            Phase::of_stage(Stage::PreRender).len(),
            PRE_RENDER_CALLS.len()
        );
    }

    #[test]
    fn the_region_is_written_in_place_and_the_rest_kept() {
        let page =
            format!("# Frame\r\n\r\nBefore.\r\n\r\n{BEGIN} -->\r\nold\r\n{END}\r\n\r\nAfter.\r\n");
        let written = with_region(&page).unwrap();
        assert!(written.starts_with("# Frame\n\nBefore.\n\n"));
        assert!(written.ends_with(&format!("{END}\n\nAfter.\n")));
        assert!(!written.contains("old"));
        assert_eq!(
            with_region(&written).unwrap(),
            written,
            "a second run is the same"
        );
        assert!(with_region("# Frame\n").unwrap_err().contains("no `"));
        assert!(with_region(&format!("{BEGIN} -->\n"))
            .unwrap_err()
            .contains("with no"));
    }
}
