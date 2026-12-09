//! The cutout kind: each `cutout` root's clips played on animation's clock,
//! by the rig's skeletal machinery, the pose written onto its bones.
//!
//! A root is met in `meet`, before the rules run: its bones become a
//! skeleton ([`BoneRig`]), its `.cutout.toml` is read and folded into that
//! skeleton's setup pose, and a [`SkeletalSync`] of its own poses it (two
//! characters may each have a `walk`). From then the root's `animator` is
//! read as every clip's is, onto the core's one state (#1671): `clip`,
//! `playing`, `speed`, `loop`, a crossfade through `blend_target`, layers
//! with masks and weights. After each step
//! the composed pose goes onto the bones' transforms, and the base clip's
//! events that the step passed reach scripts as `on_animation_event`, by
//! the property clips' rule ([`flint_animation::property::events_passed`]).

use crate::clip::CutoutClip;
use crate::CUTOUT;
use flint_animation::clip::AnimationEvent;
use flint_animation::playback_state::Advanced;
use flint_animation::property::events_passed;
use flint_animation::{ClipKind, ClipNews, ClipPlaybackState, Playing};
use flint_core::components as comp;
use flint_core::project::{AssetKind, Project};
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_rig::bones::{write_pose, BoneRig};
use flint_rig::skeletal_sync::SkeletalSync;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// The kind's name, in logs and the load line.
pub const KIND: &str = "cutout";

/// Where the kind plays in a frame: after the skeletal kind (10), before
/// node clips (20) and flipbooks (30), so a flipbook face on a cutout head
/// reads the pose of this frame.
pub const SLOT_CUTOUT: u32 = 15;

/// One cutout character.
struct Character {
    rig: BoneRig,
    sync: SkeletalSync,
    /// Each clip's events, by clip name.
    events: HashMap<String, Vec<AnimationEvent>>,
}

/// Where a scene's files are found, for the clips a root names.
#[derive(Clone)]
struct Files {
    project: Project,
    scene_dir: PathBuf,
}

/// Every cutout root's character, by root.
#[derive(Default)]
pub struct CutoutKind {
    characters: BTreeMap<EntityId, Character>,
    files: Option<Files>,
    /// Clips handed in directly ([`Self::add_clips`]), by file name: read
    /// before the files.
    given: HashMap<String, Vec<CutoutClip>>,
}

impl CutoutKind {
    /// A kind that reads clip files from `scene_path`'s folder and the
    /// project's `animations/`.
    pub fn new(project: &Project, scene_path: &str) -> Self {
        let scene_dir = Path::new(scene_path)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        Self {
            files: Some(Files {
                project: project.clone(),
                scene_dir,
            }),
            ..Self::default()
        }
    }

    /// Clips a root's `clips = "<name>"` finds without a file (tests, a
    /// host that made them).
    pub fn add_clips(&mut self, name: &str, clips: Vec<CutoutClip>) {
        self.given.insert(name.to_string(), clips);
    }

    /// The rig of the character at `root`, once met.
    pub fn rig(&self, root: EntityId) -> Option<&BoneRig> {
        self.characters.get(&root).map(|c| &c.rig)
    }

    /// The clips a root names: handed in, else the file found from the
    /// scene (its folder, `animations/` beside it, the project's
    /// `animations/`).
    fn clips_of(&self, name: &str) -> Result<Vec<CutoutClip>, String> {
        if let Some(clips) = self.given.get(name) {
            return Ok(clips.clone());
        }
        let Some(files) = &self.files else {
            return Err(format!("no project to find `{name}` in"));
        };
        let mut tried = Vec::new();
        let mut places = vec![
            files.scene_dir.join(name),
            files.scene_dir.join("animations").join(name),
        ];
        if let Ok(found) = files
            .project
            .resolve(AssetKind::Files, name, &files.scene_dir)
        {
            places.insert(0, found);
        }
        places.push(files.project.root.join("animations").join(name));
        for path in places {
            if flint_core::vfs::exists(&path) {
                let text = flint_core::vfs::read_to_string(&path)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                return crate::clip::parse(&text).map_err(|e| format!("{}: {e}", path.display()));
            }
            tried.push(path.display().to_string());
        }
        Err(format!("`{name}` is in none of {}", tried.join(", ")))
    }

    /// A root met for the first time: its rig and its clips.
    fn meet_root(&self, world: &FlintWorld, root: EntityId) -> Option<Character> {
        let rig = BoneRig::of(world, root)?;
        let mut sync = SkeletalSync::new();
        sync.add_skeleton(root, rig.skeleton.clone());
        let mut events = HashMap::new();
        let file = world.view(root, CUTOUT).str("clips", "").to_string();
        if !file.is_empty() {
            match self.clips_of(&file) {
                Ok(clips) => {
                    for clip in clips {
                        let mut missing = Vec::new();
                        let skeletal =
                            clip.to_skeletal(&rig.skeleton, &mut |b| missing.push(b.to_string()));
                        if !missing.is_empty() {
                            log::warn!(
                                "cutout `{}`: clip `{}` keys bone(s) {} the rig hasn't",
                                world.get_name(root).unwrap_or("?"),
                                clip.name,
                                missing.join(", ")
                            );
                        }
                        events.insert(clip.name.clone(), clip.events.clone());
                        sync.add_clip(skeletal);
                    }
                }
                Err(e) => log::warn!(
                    "cutout `{}`: its clips: {e}",
                    world.get_name(root).unwrap_or("?")
                ),
            }
        }
        Some(Character { rig, sync, events })
    }
}

/// What one step did to a playback's clock, read from before and after
/// (the skeletal sync steps the clock with the pose).
fn advanced(before: &ClipPlaybackState, after: &ClipPlaybackState, duration: f64) -> Advanced {
    if !before.playing {
        return Advanced::Held;
    }
    let forward = before.speed >= 0.0;
    if before.looping {
        let wrapped = if forward {
            after.time < before.time
        } else {
            after.time > before.time
        };
        return if wrapped {
            Advanced::Wrapped
        } else {
            Advanced::Moved
        };
    }
    let at_end = if forward {
        after.time >= duration
    } else {
        after.time <= 0.0
    };
    if !after.playing || at_end {
        Advanced::Finished
    } else {
        Advanced::Moved
    }
}

impl ClipKind for CutoutKind {
    fn name(&self) -> &'static str {
        KIND
    }

    fn slot(&self) -> u32 {
        SLOT_CUTOUT
    }

    fn clip_count(&self) -> usize {
        self.characters.values().map(|c| c.sync.clip_count()).sum()
    }

    fn has_clip(&self, clip: &str) -> bool {
        self.characters
            .values()
            .any(|c| c.sync.get_clip_duration(clip).is_some())
    }

    /// Each root met (its rig and clips, once); a root gone is dropped.
    fn meet(&mut self, world: &FlintWorld) {
        let roots = world.entities_with_component(CUTOUT);
        self.characters.retain(|id, _| roots.contains(id));
        for &root in roots {
            if !self.characters.contains_key(&root) {
                if let Some(character) = self.meet_root(world, root) {
                    self.characters.insert(root, character);
                }
            }
        }
    }

    /// On a root it has met, with an `animator`: one of that character's own
    /// clips.
    fn duration_of(&self, world: &FlintWorld, entity: EntityId, clip: &str) -> Option<f64> {
        let character = self.characters.get(&entity)?;
        if !world.get_components(entity)?.has(comp::ANIMATOR) {
            return None;
        }
        character.sync.get_clip_duration(clip)
    }

    fn composes(&self) -> bool {
        true
    }

    fn follow(
        &mut self,
        world: &FlintWorld,
        entity: EntityId,
        state: &mut ClipPlaybackState,
        started: bool,
    ) {
        if let Some(character) = self.characters.get_mut(&entity) {
            character.sync.follow(world, entity, state, started);
        }
    }

    /// Each character stepped and composed, its pose onto its bones, its
    /// base clip's passed events into `news`.
    fn advance(
        &mut self,
        world: &mut FlintWorld,
        mut playing: Playing<'_>,
        dt: f64,
        news: &mut ClipNews,
    ) {
        flint_core::scope!("animation::cutout");
        for (root, state) in playing.iter_mut() {
            let Some(character) = self.characters.get_mut(&root) else {
                continue;
            };
            let before = state.clone();
            character.sync.advance_and_compute(root, state, dt, news);
            character.sync.write_back(world, root, state);
            if let Some(skeleton) = character.sync.skeleton(&root) {
                if !skeleton.posed.is_empty() {
                    write_pose(world, &character.rig.bones, &skeleton.posed);
                }
            }
            let after = &*state;
            // A clip that changed in the step (a crossfade settled) says
            // nothing for it
            if before.clip_name != after.clip_name {
                continue;
            }
            let Some(events) = character.events.get(&after.clip_name) else {
                continue;
            };
            let duration = character
                .sync
                .get_clip_duration(&after.clip_name)
                .unwrap_or(0.0);
            let how = advanced(&before, after, duration);
            for event in events_passed(events, before.time, after.time, how, before.speed, duration)
            {
                news.passed(root, &after.clip_name, &event.event_name);
            }
        }
    }

    fn forget(&mut self, entity: EntityId) {
        if let Some(c) = self.characters.get_mut(&entity) {
            c.sync.forget(&entity);
        }
    }

    fn clear(&mut self) {
        self.characters.clear();
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(time: [f64; 2], playing: bool, looping: bool, speed: f64) -> Advanced {
        let mut a = ClipPlaybackState::new("walk".into(), speed, looping, playing);
        a.time = time[0];
        let mut b = a.clone();
        b.time = time[1];
        advanced(&a, &b, 1.0)
    }

    #[test]
    fn a_step_is_read_from_its_clock() {
        assert_eq!(steps([0.2, 0.3], true, true, 1.0), Advanced::Moved);
        assert_eq!(steps([0.9, 0.1], true, true, 1.0), Advanced::Wrapped);
        assert_eq!(steps([0.1, 0.9], true, true, -1.0), Advanced::Wrapped);
        assert_eq!(steps([0.9, 1.0], true, false, 1.0), Advanced::Finished);
        assert_eq!(steps([0.2, 0.2], false, true, 1.0), Advanced::Held);
    }
}
