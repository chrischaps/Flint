# ADR 0144: A scene lays its own buses over the project's

Status: accepted, 2026-12-03 (#2078). Amends [ADR 0127](0127-the-mixer-is-a-trait-and-buses-are-data.md)'s
"Buses in a scene table".

## Context

ADR 0127 made buses data, declared in `flint.toml`'s `[audio.buses]`. It
turned down a scene table because "buses are the game's, not a scene's: a
transition would have to agree with the last scene's table." That holds for
a game whose scenes share one mix. It fails for a project of many demos:
flint-demos' Soundings needs `world`, `weather`, `bells` and `signal`, and a
music duck under `signal`, and with the table in `flint.toml` every other
demo in that project mixes through them too. A script also had no way to
ask which buses there are, so Soundings' mixer desk drew its tree from a
copy in its own `tour.toml`, which could drift from what the mixer made.

## Decision

- **`[audio.buses.<name>]` in a scene file**, the keys of `flint.toml`'s
  (`parent`, `volume`, `lowpass`, `duck`, and #2077's `reverb` and `echo`),
  is read as the scene is built
  (`Buses::with_scene`) and laid over the project's for as long as the scene
  is loaded (`AudioEngine::set_scene_buses`). The next scene's build takes it
  off first. A bus the project has (a built-in included) takes the scene's
  `volume`, `lowpass`, `duck`, `reverb` and `echo` and keeps its parent: a scene can't move a
  bus another scene's sounds are on. What it changed goes back to what the
  bus had when the scene came, whatever was set since.
- **A scene's own buses are numbered after every other**, so taking them off
  is truncating the table, here and in the worklet (`Command::BusDrop`, op
  36, children first). A number is used again by the next scene's buses,
  which keeps a long run inside the worklet's 255. A bus declared while the
  scene was loaded (an extension's) is made again after the drop.
- **A sound outlives its bus.** A one-shot or an `audio_source` tail still
  playing at the transition plays to its end on its track (kira's
  `persist_until_sounds_finish`, the worklet's `persist`), and counts for the
  nearest bus left above it, or for none (`Bus::GONE`), so a duck does not
  stay down.
- **`--music-volume` and `--sfx-volume` hold under a scene's volume** for the
  two built-ins, as under any the game sets (#2071's run scale, a factor of
  the mixed volume and not of the game's): a muted capture stays muted when
  a scene sets the music's volume.
- **A scene's `[audio]` takes `buses` alone.** The one-shot cap
  (`oneshots_per_sound`, #2073) and Doppler (`doppler`, #2075) are the
  project's; a scene that says either is told they go in `flint.toml`.
- **`audio_buses()`** lists each bus as `#{ name, parent }`, in the mixer's
  order (a parent before its children), `parent` being `"master"` for the
  main track. It is the audio module's state, set before the scene's
  scripts' `on_init`, from the engine; with no sound opened (a capture,
  `render --scripts`) from the project's and the scene's tables.
- **`flint check` holds names to the scene's buses**: the audio package's
  `SceneChecks` entry makes the table as the player would (`bad-buses`, an
  error, on table `audio` with the key) and holds each `audio_source.bus` to
  it; the scripts pass holds a literal in a parameter named `bus`, and `bus`
  in `play_sound` / `play_sound_at`'s options, to the buses of every scene
  that runs the script, a module to those of any scene. A miss is
  `unknown-bus`, a warning: a sound plays on sfx, and an extension may
  declare the bus from Rust.
- A table that doesn't read is said at load (`load` target) and the scene
  plays on the project's buses.

## Alternatives considered

- **Buses in `flint.toml` only, a demo's switched on by its scripts**
  (`set_bus_volume(.., 0)` for the others' buses). The other demos still
  carry them, and `flint check` can't say which scene has which.
- **A scene may reparent a project bus.** A one-shot from the last scene
  would then hop parents mid-sound, and the worklet makes a bus once. A
  scene that wants another tree declares buses of its own names.
- **Numbering a scene's buses by name among the project's.** Taking them off
  would renumber the project's under every live sound and the worklet.

## Consequences

- Soundings' four buses and its duck move into its scene, and the demo run
  after it has only `sfx` and `music` (flint-demos, handed over in #2078).
- Two scenes can give a bus of the same name different parents; each is
  right while its scene is loaded, and a script both run is checked against
  both.
- ADR 0127's "a second, different table only adds buses" still holds for
  project tables; a scene's is the one table that takes buses away.
