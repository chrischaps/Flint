### The player's saved volumes hold from a run's first sample (#2153)
**Package.** audio
**What changed.** A `--frame-step` run (and so a `--sound-out` mix, a `flint capture` take's `sound.wav` and a playtest) used to let its first frame through at full volume under the player's `audio.user.toml`: 767 samples with `music = 0` and `sfx = 0`, 127 with `master = 0`. It is now silent from sample 0, and a half is a half from sample 0, through a game's own `set_bus_volume` at its start too (which used to fade from full volume, not from the saved level). The run's `--music-volume` / `--sfx-volume` now land at once, as the saved volumes do. A run at unity mixes the same samples as before (FlintKart's race start, byte for byte).
**What to do.** Nothing.
