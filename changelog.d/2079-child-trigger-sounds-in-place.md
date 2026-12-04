### An `audio_trigger` under a parent sounds from where it is drawn (#2079)
**Package.** audio
**What changed.** A trigger's `on_collision`, `on_enter` and `on_exit` sounds play at the entity's place in the world, as an `audio_source` always has. They used to play at its `transform.position` alone, which for a child is its offset under its parent, so a trigger under a moved root sounded from near the scene's origin. A trigger with no parent is heard where it was before.
**What to do.** Nothing. A scene that stood its triggers in the world to work around this can put them back under their parent.
