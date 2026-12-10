//! The stages of a frame (ADR 0117 decision 1), public since ADR 0137.

/// An enum of a frame's parts whose variants' doc comments are also its
/// `doc()` (#2260): one text, read by rustdoc and by `flint describe`.
/// Each variant carries its label, which is its `label()`. The stages here
/// and the player's perf phases (`flint_player::Phase`) are made by it.
#[doc(hidden)]
#[macro_export]
macro_rules! frame_enum {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $(
                $(#[doc = $doc:literal])*
                $variant:ident = $label:literal,
            )*
        }
    ) => {
        $(#[$meta])*
        $vis enum $name {
            $(
                $(#[doc = $doc])*
                $variant,
            )*
        }

        impl $name {
            /// The name, for a profiler scope's detail (#1096) and
            /// `flint describe`.
            pub fn label(self) -> &'static str {
                match self {
                    $($name::$variant => $label,)*
                }
            }

            /// What has happened by then and who hears it: the variant's
            /// doc comment as one line of prose, its links' targets left
            /// out (#2260).
            pub fn doc(self) -> String {
                let raw: &[&str] = match self {
                    $($name::$variant => &[$($doc),*],)*
                };
                $crate::__frame_enum_prose(raw)
            }
        }
    };
}

/// A doc comment's lines as one line: paragraphs joined, `[text](target)`
/// and `` [`Item`] `` read as their text: `frame_enum!`'s `doc()`.
pub fn prose(lines: &[&str]) -> String {
    let joined = lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut out = String::with_capacity(joined.len());
    let mut rest = joined.as_str();
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find(']') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        out.push_str(&after[..close]);
        rest = &after[close + 1..];
        if let Some(target) = rest.strip_prefix('(') {
            if let Some(end) = target.find(')') {
                rest = &target[end + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

frame_enum! {
/// The stages of a frame, in the order the player's `tick` runs them (ADR
/// 0117 decision 1). A subsystem's `update` is called at each, after the
/// player's own work of the stage before it and before its own work of this
/// one, and then each extension's `PlayerExtension::update` (decision 5,
/// #754). `flint_player::Stage` is this type.
///
/// A stage is named for the kernel work it follows; the perf readout's
/// phases (F2, `--perf`, a hitch's line, a trace's `phases` track) are
/// named for the work they hold. So a subsystem's time at `Scripts` is
/// counted in the `physics` phase, at `Physics` in `script ui` and at
/// `ScriptUi` in `anim/fx`: `flint describe`'s `stages[].phase` gives each
/// stage's (#2260).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Stage {
    /// The frame's very start, before the clock ticks, in place of the
    /// player's pad polling while a subsystem has the pads
    /// ([`Pads`](crate::Pads)): where the rhythm session drains its capture
    /// into input (ADR 0018). Run by the host, which owns the clock, not by
    /// the core's step; a host with no pads (a capture) skips it.
    Clock = "clock",
    /// The clock has ticked and scripted input is in; before the transition
    /// advances and before extensions' `pre_update`. Where outside input for
    /// scripts is queued (the expression feed).
    Input = "input",
    /// After extensions' `pre_update`, before scripts' `on_update`.
    PreScripts = "pre_scripts",
    /// After `on_update`, before the fixed physics steps.
    Scripts = "scripts",
    /// Inside each fixed physics step, before Rapier's step. Delivered
    /// through [`Subsystem::fixed_update`](crate::Subsystem::fixed_update)
    /// with a [`FixedCtx`](crate::FixedCtx), once a step, not through
    /// `update`; named here so the schedule is whole in one place.
    FixedStep = "fixed_step",
    /// After the fixed steps, before the camera follows the player: where
    /// a controller places the eye in the kernel's `PlayerView` (ADR 0138
    /// decision 2; the first-person package's controller, #1618, and the
    /// vehicle package's chase camera, #1631). The kernel clears the view's
    /// last eye just before, and moves the camera and the listener to the
    /// eye straight after.
    View = "view",
    /// After the camera followed the frame's eye.
    Physics = "physics",
    /// After the style tweens move on with game time, before the frame's
    /// script commands: where the animation package moves `tween`'s field
    /// tweens (#734, #1620), while the game state lets scripts run.
    Tweens = "tweens",
    /// After script commands and camera overrides: the camera is final for
    /// the frame.
    PostPhysics = "post_physics",
    /// After `on_draw_ui` and the draw commands.
    ScriptUi = "script_ui",
    /// After the late models, before the animation clock (ADR 0138's
    /// `Sound`, #1619): where the audio package reloads changed sounds,
    /// plays the frame's triggers ([`StageCtx::events`](crate::StageCtx::events))
    /// and updates the scene's sources. A capture runs it too, with no
    /// sound to play.
    Sound = "sound",
    /// After the frame's sound, before the bones go to the GPU: the clock
    /// clips run on (the animation package's clips, layers, sequences and
    /// the kinds other packages register, flipbooks among them), and one-shot
    /// ends and sequence cues to the scripts (ADR 0139, #1620). A capture
    /// keeps its own animation and doesn't run it.
    Animate = "animate",
    /// After the bones go to the GPU, before the particles: bone probes,
    /// then two-bone IK, the last writers of transforms (ADR 0138's `Pose`).
    /// A capture doesn't run it.
    Pose = "pose",
    /// After audio triggers, animation and particles.
    Animation = "animation",
    /// After the asset makers' frame (`flint_package::assets`: the procgen
    /// queue) and what moves on with it (living props). Named for what the
    /// kernel does there, not for a package (#1632).
    MadeAssets = "made_assets",
    /// After the renderer's sync, the frame's post overrides and a
    /// script's quality settings; before the frame's input is cleared.
    Sync = "sync",
    /// Before the frame is encoded. Delivered through
    /// [`Subsystem::frame_inputs`](crate::Subsystem::frame_inputs) and
    /// [`post_encode`](crate::Subsystem::post_encode), with the renderer,
    /// not through `update`; named here so the schedule is whole in one
    /// place. `frame_inputs` is called in the renderer's sync, before
    /// [`Stage::Sync`]; `post_encode` after the scene is encoded, before
    /// the HUD.
    PreRender = "pre_render",
}
}

impl Stage {
    /// Every stage, in the order the player's frame runs them: the
    /// [`UPDATES`](Self::UPDATES) with [`Stage::FixedStep`] after
    /// [`Stage::Scripts`] and [`Stage::PreRender`] last. What `flint
    /// describe` lists (#2184).
    pub const ALL: [Stage; 17] = [
        Stage::Clock,
        Stage::Input,
        Stage::PreScripts,
        Stage::Scripts,
        Stage::FixedStep,
        Stage::View,
        Stage::Physics,
        Stage::Tweens,
        Stage::PostPhysics,
        Stage::ScriptUi,
        Stage::Sound,
        Stage::Animate,
        Stage::Pose,
        Stage::Animation,
        Stage::MadeAssets,
        Stage::Sync,
        Stage::PreRender,
    ];

    /// Every stage `update` hears in the player's frame, in order: the
    /// host's [`Stage::Clock`], then the core's.
    pub const UPDATES: [Stage; 15] = [
        Stage::Clock,
        Stage::Input,
        Stage::PreScripts,
        Stage::Scripts,
        Stage::View,
        Stage::Physics,
        Stage::Tweens,
        Stage::PostPhysics,
        Stage::ScriptUi,
        Stage::Sound,
        Stage::Animate,
        Stage::Pose,
        Stage::Animation,
        Stage::MadeAssets,
        Stage::Sync,
    ];
}

frame_enum! {
/// Where in each fixed step a subsystem's work goes (ADR 0138 decision 2,
/// #1617), heard through [`Subsystem::step`](crate::Subsystem::step) in
/// this order, each stage over every subsystem before the next:
///
/// | Step stage | Who |
/// |---|---|
/// | `Control` | a controller's walk (the first-person package's, #1618) |
/// | `SyncIn` | physics: new bodies and joints, kinematic poses, colliders, joint targets |
/// | `Forces` | every `fixed_update` (vehicle, a game's own) |
/// | `Integrate` | physics: Rapier's step, then the step's contacts onto the bus |
///
/// A step runs only while the game state runs physics, and a capture runs
/// none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StepStage {
    /// The step's start, before physics reads the world: a controller's
    /// walk (the first-person package's, #1618).
    Control = "control",
    /// Physics takes the world in: new bodies and joints, kinematic poses,
    /// colliders, joint targets.
    SyncIn = "sync_in",
    /// Every subsystem's `fixed_update`, the default of `step` here: forces
    /// and impulses on the bodies (the vehicle package's, a game's own).
    Forces = "forces",
    /// Rapier's step, then the step's contacts onto the frame's event bus.
    Integrate = "integrate",
}
}

impl StepStage {
    /// Every step stage, in the order a step runs them.
    pub const ALL: [StepStage; 4] = [
        StepStage::Control,
        StepStage::SyncIn,
        StepStage::Forces,
        StepStage::Integrate,
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_stage_update_hears_has_its_own_label() {
        let mut labels: Vec<_> = Stage::UPDATES.iter().map(|s| s.label()).collect();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), Stage::UPDATES.len());
        assert!(!Stage::UPDATES.contains(&Stage::PreRender));
        assert!(!Stage::UPDATES.contains(&Stage::FixedStep));
        assert_ne!(Stage::FixedStep.label(), Stage::PreRender.label());
    }

    /// `ALL` is `UPDATES` in its order, with the two stages `update`
    /// doesn't hear where the frame runs them, each once.
    #[test]
    fn all_is_the_updates_with_the_fixed_step_and_pre_render_in_place() {
        let updates: Vec<_> = Stage::ALL
            .iter()
            .filter(|s| !matches!(s, Stage::FixedStep | Stage::PreRender))
            .copied()
            .collect();
        assert_eq!(updates, Stage::UPDATES);
        let at = |s| Stage::ALL.iter().position(|x| *x == s).unwrap();
        assert_eq!(at(Stage::FixedStep), at(Stage::Scripts) + 1);
        assert_eq!(at(Stage::PreRender), Stage::ALL.len() - 1);
        let mut labels: Vec<_> = Stage::ALL.iter().map(|s| s.label()).collect();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), Stage::ALL.len());
    }

    /// Each stage's `doc` is its doc comment as prose: one line, no link
    /// targets, every stage and step stage with one (#2260).
    #[test]
    fn each_stage_says_what_has_happened_by_then() {
        assert_eq!(
            Stage::Scripts.doc(),
            "After `on_update`, before the fixed physics steps."
        );
        let clock = Stage::Clock.doc();
        assert!(
            clock.contains("subsystem has the pads (`Pads`): where"),
            "{clock}"
        );
        assert!(!clock.contains("crate::"), "{clock}");
        assert!(!clock.contains('\n'), "{clock}");
        let render = Stage::PreRender.doc();
        assert!(
            render.contains("`Subsystem::frame_inputs` and `post_encode`"),
            "{render}"
        );
        assert!(render.contains("before `Stage::Sync`"), "{render}");
        for stage in Stage::ALL {
            assert!(stage.doc().len() > 20, "{stage:?}");
        }
        for stage in StepStage::ALL {
            assert!(stage.doc().len() > 20, "{stage:?}");
        }
    }

    #[test]
    fn prose_reads_links_as_their_text() {
        assert_eq!(
            prose(&[" a [`X`](crate::X) and", " [`Y`], [z"]),
            "a `X` and `Y`, [z"
        );
    }
}
