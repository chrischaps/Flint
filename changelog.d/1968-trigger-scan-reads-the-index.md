### A scene with thousands of entities no longer pays for `audio_trigger` every frame: 3-4 ms to 0.01 ms (#1968)
**Package.** audio
**What changed.** The audio package looks for new `audio_trigger` entities every frame, and it used to do it by copying every entity's name and component list. It now reads the world's component index, so the per-frame cost follows the number of triggers, not the size of the scene. 5,000 still procgen trees with no trigger: `audio::update` went from 3.0-4.3 ms a frame to 0.009-0.012 ms. A trigger added mid-run (a spawned entity, or `audio_trigger` set on one that had none) still plays from the next frame. Loading a scene's `audio_source` files reads the index too. The trace has a new `audio::trigger_rules` scope.
**What to do.** Nothing.
