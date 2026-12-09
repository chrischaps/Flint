### `bloom_threshold` follows `auto_exposure`: what glows is what's bright on screen (#1919)
**Package.** engine
**What changed.** With `[post_process] auto_exposure = true`, bloom's threshold compares a pixel's brightness after the adapted exposure, not its light in the scene. Sunlit snow no longer blooms almost everywhere while a forest's shade blooms nowhere: each glows as bright as it looks. The meter runs before bloom now, so a frame's description lists `Auto exposure` ahead of `Bloom`. A scene without `auto_exposure` draws exactly as before.
**What to do.** A scene with `auto_exposure` that tuned `bloom_threshold` for the scene's light may want it tuned again for the screen's: 1.0 is the brightness that shows as white before tonemapping.
