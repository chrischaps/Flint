### A particle effect can start in its steady state: `prewarm` (#1728)
**Package.** particles
**What changed.** `prewarm = <seconds>` (or `true` for the longest lifetime) on an emitter, on an effect file's top level, or on the `particle_effect` component places the effect already that old: the seconds are simulated at the fixed 1/60 s step before its first frame, with the budgets and sub-emitters binding as in play, so a scene opens on a gathered flock rather than bare emitters. `play_effect(name, x, y, z, prewarm)` does the same for a detached effect, and `play_effect` honours the effect's own key. Files and scenes without the key play as before.
**What to do.** Nothing. To open on an effect's steady state, add `prewarm = true` to it.
