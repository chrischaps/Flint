# Music Sessions

> **Package:** `music`, a feature package: a game has `music_session` and the `music` script module only when its `[packages]` lists `music = "*"`. Charts judged against the music are the `rhythm` package's, which lives in its own repository, [chrischaps/flint-rhythm](https://github.com/chrischaps/flint-rhythm), and brings `music` with it: a game lists it as `rhythm = { version = "^0.1", git = "https://github.com/chrischaps/flint-rhythm" }` and runs `flint build` ([Packages](packages.md)). The `conducted` module is music's, filled by rhythm while a chart is judged.

A music session gives a scene its music: a suite's stems play sample-locked on the audio clock, and scripts keep time by it with `music_beat()`, `music_bar()` and `music_section()`. Give it a beatmap chart as well and it becomes a rhythm game: the chart says what the player's controller should be doing on each beat, and the world's audio and visuals come apart or re-gather as one thing depending on how well the two agree. The machinery lives in the `music` package's crate, `flint-music`, and the `rhythm` package's three, `flint-rhythm`, `flint-input-capture` and `flint-rhythm-game` (in the rhythm repository), and is switched on per scene by a `music_session` component. The rhythm half grew out of Starchild but nothing in it is game-specific: any scene with a suite manifest and a chart can run one.

The design rule throughout is "linear composition, adaptive playback": the music is authored once as a suite, and the engine adapts *how it is played back*, never what it is.

## The Crates

**`flint-music`** is music without a game. It parses suite manifests, validates them against the stem files, keeps musical time (tempo map, conductor), plays a suite's stems sample-locked on buses the manifest names, schedules bus events (gain, low-pass, detune) on the musical grid, reads the latency calibration on record, and renders a scripted session offline to WAV. Any game with music can use it: the showcase film's score is mixed by it, with no chart and no judgment.

**`flint-rhythm`** is the rhythm game built on it. It parses and validates beatmap charts, holds a rhythm suite to its contract (below), judges input against the chart, integrates the result into a single coherence value, drives the stem mixer through the disintegration ladder, sequences reintegration after a full fail, records and replays sessions, and drives the rumble motors from the beat. It depends on `flint-music` and never the other way round. Neither crate touches a gamepad.

**`flint-input-capture`** owns the gamepad on a dedicated thread polling at 1 kHz (default), far above frame rate, so pulse timing resolves at millisecond granularity instead of once per frame. Every event is stamped with a *compensated suite sample*: the bridged audio-clock sample minus the total judgment offset (measured output latency plus tap calibration), so the event carries the musical moment the player was responding to. On Windows the crate uses gilrs on the XInput backend rather than the default ([ADR 0011](https://github.com/chrischaps/Flint/blob/main/docs/adr/0011-gilrs-on-the-xinput-backend.md), gilrs XInput backend), because the default backend delivers nothing to console applications. gilrs reads XInput only every 10 ms, though, on a thread of its own, so on Windows the capture thread calls `XInputGetState` itself at its own rate and stamps each change on the read that saw it (#1848). gilrs only names the pads there.

**`flint-rhythm-game`** joins the two to the player and the CLI: it fills the chart judge `flint-music` leaves open with the rhythm session, and adds `flint music calibrate` and `flint music chart`.

A player links `flint-music` when the game's `[packages]` lists `music`, and the rhythm crates when it lists `rhythm` by its source and was built with `flint build`. A game with `music` alone links none of the three, and plays a charted suite as music, saying on the console that the chart isn't judged and where the `rhythm` package lives. Without an audio device or a gamepad a session degrades, as described below.

## Keeping Time

A suite with no chart is music for a scene to keep time by. [`flint-examples/music_clock.scene.toml`](https://github.com/chrischaps/flint-examples/blob/main/music_clock.scene.toml) is one: two stems, a pad and a bell, on buses its suite names itself, and an event script that opens the pad's low-pass on the way into the second section. The path from the suite's files to a script's beat is short:

```mermaid
flowchart TB
    man["NAME.suite.toml<br/>tempo map, sections, buses"] --> ses
    wav["the stems<br/>one sound file for each bus that has one"] --> ses
    ev["NAME.events.toml<br/>bus changes at bars and beats"] --> sch["the scheduler<br/>turns each musical time into a sample, once"]
    sch --> ses
    ses["the suite session<br/>starts every stem on one clock tick"] --> mix["the audio package's mixer<br/>one bus for each of the suite's buses"]
    mix --> clk["the mixer's clock<br/>counts samples, never changes speed"]
    clk --> con["the conductor<br/>samples to beat, bar and section by the tempo map,<br/>less the measured output latency"]
    con --> scr["a script reads<br/>music_beat, music_bar, music_section"]
    class man,wav,ev file
    class sch,ses,con,mix,clk pkg
    class scr you
```

<p class="diagram-key"><span class="file">a file of the suite</span><span class="pkg">the music and audio packages</span><span class="you">your script</span></p>

The clock only ever counts samples. Tempo changes, bars and sections are the conductor's arithmetic over that count, so the beat cannot drift from the sound. The session is started when the scene loads, or on the first frame a sound device is there, and the beat is set for scripts each frame before they run.

The example's script reads nothing but these three functions:

<!-- script-api:begin module:music -->
<!-- Generated by `flint script api --book` from the engine's declarations (crates/flint-script/src/api/, or the ScriptModule of a feature that owns its module): edit the doc there, not here. CI's headless job runs --check-book. -->

| Function | Returns | Description |
|---|---|---|
| `music_beat()` | `num`: beats; negative in the count-in, -1.0 with no music playing | Beats since the music's first beat, with the fraction, across tempo changes. |
| `music_bar()` | `int`: the bar; -1 with no music playing | The bar the music is in, counted from 0. |
| `music_section()` | `str`: the section's name; "" before the first or with no music | The name of the section the music is in. |

<!-- script-api:end -->

In play the beat is the audio clock's, compensated for the measured output latency, so a light that flashes on the beat flashes when the ear hears it. Under `--frame-step`, in `flint render --scripts`, and with no sound device, it is the game clock's: the session's two-beat count-in, then the suite, so a capture lands each beat on the same frame every run, and `flint render flint-examples/music_clock.scene.toml --scripts --time 8.4` shows bar 3 every time. With no music in the scene the functions return `-1.0`, `-1` and `""`.

In the browser the suite plays in the `AudioWorklet`, on the audio thread, with the rest of the game's sound, and its stems and bus changes land on the same samples as on the desktop. The clock the beat is read from comes back from the worklet every 1024 frames (about 21 ms) and is carried forward between reports. If the worklet can't run, the page mixes on the main thread and the suite starts again there. The mixer underneath is `flint_music::clocked` ([ADR 0135](https://github.com/chrischaps/Flint/blob/main/docs/adr/0135-clocked-content-plays-on-a-mixer-seam.md)).

## Verb Space

Charts never see buttons. The capture thread maps physical controls onto a small **verb space**, and the chart is written in those verbs:

| Verb | Kind | Range | Meaning |
|------|------|-------|---------|
| `lean` | continuous, vec2 | [-1, 1] | Left stick. The primary tracking channel. |
| `sway` | continuous, vec2 | [-1, 1] | Right stick. |
| `pressure_l` / `pressure_r` | continuous, scalar | [0, 1] | Trigger depth. |
| `pulse` | discrete | | The one plain beat hit (South button). |
| `press` | discrete | | Rising onset of a trigger squeeze; depth is judged from the pressure stream, never carried on the event. |
| `flick` | discrete, with direction | | Right stick goes from quiet to hard deflection within a beat-scale instant. |

Which of these the pad produces is a **verb map** ([ADR 0030](https://github.com/chrischaps/Flint/blob/main/docs/adr/0030-full-verb-map-capture.md), full verb map capture):

- `prototype` (default): left stick is `lean`; South button *or* right trigger is `pulse`. Byte-identical to the earliest builds.
- `full`: left stick is `lean`, South is `pulse`, triggers become `pressure_l`/`pressure_r` streams with `press` onsets, right stick becomes `sway` plus the flick detector. The right trigger no longer emits a plain pulse.

Select it with `input_map` on the component or `--input-map` on the CLI harnesses.

## Suite Manifest and Chart

A suite is two TOML files, both carrying `schema_version = 0`.

The **manifest** (`*.suite.toml`) describes the music:

```toml
schema_version = 0

[suite]
id = "prologue"
title = "Prologue"

[audio]
sample_rate = 48000

[[tempo]]
sample = 0
bpm = 96.0
time_signature = [4, 4]

[[sections]]
name = "intro"
start_sample = 0
pulse_window_ms = 90.0

[reintegration]
re_entry_sections = ["intro", "verse"]
lead_bus = "home_theme"
reassembly_bars = 4

[buses.foundation]
file = "stems/foundation.wav"
[buses.harmony]
file = "stems/harmony.wav"
[buses.texture]
silent = true
```

The buses are the manifest's own: as many as the suite has, named as it likes, built and mixed in the order the manifest declares them. Each has a `file` or `silent = true`, and at least one must have a file. Optional `[[degraded_alternates]]` entries name a pre-composed degraded take for a bus over a sample range ([ADR 0032](https://github.com/chrischaps/Flint/blob/main/docs/adr/0032-degraded-alternate-playback.md), degraded alternate playback). A suite that only plays music needs nothing else: no `[reintegration]` and no `pulse_window_ms`, as in this one, which the showcase film's `flint-examples/film/music/*.suite.toml` are like:

```toml
[[sections]]
name = "a"
start_sample = 0

[buses.pad]
file = "stems/pad.wav"
[buses.drums]
file = "stems/drums.wav"
```

### The rhythm contract

A suite a chart is judged against keeps `flint-rhythm`'s contract on top of that (`flint_rhythm::validate_manifest`, which runs the general checks first):

- **Six buses**, exactly: `foundation`, `harmony`, `world_voice`, `home_theme`, `child_motif`, `texture` (`MissingBus`, `UnknownBus`). `home_theme` and `child_motif` are the *motif* buses and must stay isolated, never sharing a file with another bus (`MotifBusShared`).
- **`[reintegration]`** (`MissingReintegration`): `re_entry_sections` naming declared sections, a `lead_bus` that is a motif bus, `reassembly_bars` of 1 or 2.
- **A judgment window** on every section, `pulse_window_ms` (`PulseWindowMissing`; a non-positive one is `PulseWindowInvalid` in either layer).

`flint music validate` holds a suite to the rhythm contract when it declares `[reintegration]`, when it is given a `--chart`, or with `--rhythm`; otherwise to the general one.

The **chart** (`*.chart.toml`) says what the player should do, in beats:

- `[[curves]]` keys: `channel`, `beat`, `value` (one or two numbers), `interp` in `linear` | `hold` | `smooth`.
- `[[pulses]]`: `beat`, `kind` in `pulse` | `press` | `flick`, optional `window_ms`, `strength`, `direction`.
- `[[cues]]`: `beat`, `cue` name, optional `params` table. Cues reach scripts through `conducted_cues()` ([ADR 0033](https://github.com/chrischaps/Flint/blob/main/docs/adr/0033-chart-cues-fire-with-params.md), cue params and conducted cues).
- `[[intensity]]` keys: `beat`, `value`.

Both parsers are shape-tolerant on purpose. Unknown channels or kinds, and buses outside a rhythm suite's six, parse fine and are reported by `flint music validate` as coded issues; only structurally unreadable input fails to parse.

## The `music_session` Component

Add the component to any entity in the scene (`flint schema music_session` lists its fields). Only `manifest` is needed for music; `chart` makes it a rhythm game, and the fields after it are the rhythm layer's:

```toml
[entities.conductor.music_session]
manifest = "flint-examples/music/clock.suite.toml"
events = "flint-examples/music/clock.events.toml"
```

```toml
[entities.conductor.music_session]
manifest = "music/prologue.suite.toml"
chart = "music/prologue.chart.toml"
lean_mode = "arrival"
input_map = "full"
ladder_config = "config/ladder.toml"
bars = 64
quit_on_finish = false
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `manifest` | string | required | Suite manifest, from the project root |
| `events` | string | | Event script of bus changes on the musical grid (`*.events.toml`, as `flint music render` plays) |
| `chart` | string | | Beatmap chart: judge the player against it (the rhythm layer, the `rhythm` package) |
| `lean_mode` | string | `"arrival"` | `arrival` judges gross motion toward beat-anchored targets ([ADR 0013](https://github.com/chrischaps/Flint/blob/main/docs/adr/0013-arrival-lean-mode.md), arrival lean mode); `track` judges the stick against the curve on a fine grid |
| `input_map` | string | `"prototype"` | Verb map, `prototype` or `full` |
| `coherence_config` | string | `config/coherence.toml` if present | Explicit path must load; the default is optional |
| `ladder_config` | string | `config/ladder.toml` if present | Same contract |
| `gradient_config` | string | `config/gradient.toml` if present | Same contract; absent means inert |
| `haptics_config` | string | `config/haptics.toml` if present | Same contract; absent never emits an event |
| `bars` | integer | play the suite out | Stop after this many bars |
| `quit_on_finish` | bool | `false` | Exit the player when the session finishes ([ADR 0036](https://github.com/chrischaps/Flint/blob/main/docs/adr/0036-quit-on-finish.md)) |
| `tuning_config` | string | | Parsed and logged, not yet read |
| `bindings` | string | | Declarative only. The script named here must be loaded through an ordinary `script` component; the session warns if the file does not exist |

The fields from `chart` down are the rhythm layer's, so a scene that sets one uses the `rhythm` package as well. Music's schema marks each with `package = "rhythm"`, and the rhythm manifest lists them as its `[provides] fields`: `flint package used` names rhythm for a session with a `chart`, with that line to write, and `--write` writes it; in a game whose `[packages]` lists `music` alone, `flint check` reports an `unlisted-package` error naming the rhythm repository, with the hint to add `rhythm = { version = "^0.1", git = "https://github.com/chrischaps/flint-rhythm" }` and run `flint build`. (`rhythm = "*"` asks the engine for it, which doesn't carry it: one error, with the same line, and `flint package used --write` puts the line in its place.)

Paths are from the project root (the folder of the scene's `flint.toml`). A suite that fails flint-music's validation, or whose stems are missing, is reported on the console and doesn't play; the scene runs on without it.

## Lifecycle

The session is a player subsystem ([ADR 0117](https://github.com/chrischaps/Flint/blob/main/docs/adr/0117-player-subsystems-and-one-game-step.md)), built when a scene with the component is entered and dropped when it unloads. A suite with no chart takes steps 1, 2 and 4 below; a chart adds the gamepad handoff and the judgment.

1. **Shared audio manager.** The session opens on the player's existing Kira manager rather than its own ([ADR 0017](https://github.com/chrischaps/Flint/blob/main/docs/adr/0017-one-shared-audio-manager.md), shared audio manager). Stems and `audio_source` sounds share one device, one clock. If there is no audio device the session is skipped with a console notice and everything else in the scene runs.
2. **Timing offsets.** Measured output latency and tap calibration are read from the newest files under `logs/latency/` in the game root. Missing values are announced loudly on the console: run the latency harness for the former and `flint music calibrate` for the latter.
3. **Gamepad handoff.** The capture thread takes the pad for the session's duration ([ADR 0018](https://github.com/chrischaps/Flint/blob/main/docs/adr/0018-gamepad-handoff-and-inputstate-downsample.md), gilrs handoff and InputState downsample). The same event stream is down-sampled into the ordinary `InputState` so `is_action_pressed` and friends keep working frame-quantised, with a pulse press released on the *next* tick so edge detection sees a full down/up pair.
4. **Teardown** fades the stems over 50 ms, before the player clears its audio, and restores the scene's authored post-processing values. On the web, where there is no device until the Begin click, the session starts on the first frame after it.

> **While a session is active only `lean` and `pulse` reach `InputState`.** Every other pad control is dropped inside the capture crate. Keyboard input stays on winit throughout. This is an accepted gap of [ADR 0018](https://github.com/chrischaps/Flint/blob/main/docs/adr/0018-gamepad-handoff-and-inputstate-downsample.md); design your session scenes so that nothing else needs the pad.

A chart session ticks once per frame, first, before the game clock ticks and in place of the player's own pad polling. Each tick drains capture events, judges them, advances coherence, observes the ladder, runs the reintegration sequencer and applies the resolved mixer state; then, before the scripts run, it publishes a `ConductedSnapshot` and the music clock.

```mermaid
flowchart TB
    subgraph core["the chart session, once a frame"]
        direction TB
        judge["judgment<br/>the input against the chart"] --> coh["coherence<br/>one number, 0 to 1"]
        coh --> lad["the ladder picks a rung<br/>the reintegration sequencer runs a full fail"]
    end
    pad["the gamepad<br/>read at 1 kHz on its own thread"] --> st["each event stamped with<br/>the suite sample it answers"]
    chart["NAME.chart.toml<br/>curves, pulses, cues"] --> judge
    st --> judge
    lad -- "the audio half" --> mix["the stem mixer<br/>gain, low-pass, detune on each bus"]
    lad -- "the visual half" --> post["post-processing<br/>blur, chromatic aberration, desaturation"]
    core --> snap["the conducted snapshot<br/>what a script's conducted calls read"]
    class pad you
    class chart file
    class st,judge,coh,lad,mix,snap pkg
    class post kernel
```

<p class="diagram-key"><span class="you">the player</span><span class="file">a file</span><span class="pkg">the rhythm and music packages</span><span class="kernel">the kernel</span></p>

Where each part sits in [the frame](../architecture/frame.md#the-stages-of-tick):

| Stage | What the session does there |
|---|---|
| `Clock` | Drains the capture, judges, advances coherence, the ladder and the sequencer, and sets the mixer |
| `PreScripts` | Publishes the conducted snapshot and the music clock for this frame's scripts |
| `MadeAssets` | Writes the rung's visual half into the frame's post-processing values, where no script overrode them |

The sections below take the boxes one at a time.

## Coherence

Everything downstream sees one number in [0, 1] ([ADR 0010](https://github.com/chrischaps/Flint/blob/main/docs/adr/0010-coherence-as-asymmetric-leaky-integrator.md), coherence model). It is a leaky integrator with asymmetric, bar-denominated time constants: the continuous tracking signal sets a per-step target and the value eases toward it, rising with `rise_bars` and falling with `fall_bars`. Judged pulses enter as bounded impulses: a hit nudges up by how clean it was, a miss down by `miss_penalty`, a spurious pulse by `spurious_penalty` (default 0, because this is flow, not evaluation). The `sway` and pressure channels have weights that default to 0, so an unmodified config produces bit-identical values on any chart. All of it is plain `f64` arithmetic in a fixed order: same records in, same value out. Every knob is in `config/coherence.toml` and reloadable mid-session.

## The Ladder

The disintegration ladder ([ADR 0015](https://github.com/chrischaps/Flint/blob/main/docs/adr/0015-disintegration-ladder-as-data.md), disintegration ladder config) is ordered rungs, each with a coherence threshold and a full description of the degraded state. It is data, `config/ladder.toml`, hot-reloadable:

```toml
schema_version = 0
arm_above = 0.8

[[rungs]]
name = "haze"
enter_below = 0.6
exit_above = 0.7
ramp_ms = 350.0
[rungs.audio]
lpf_hz = 4000.0
thin_db = { texture = -6.0 }
[rungs.visual]
desaturate = 0.3

[[rungs]]
name = "dropout"
enter_below = 0.3
exit_above = 0.45
[rungs.audio]
drop = ["texture"]
warble_depth_semitones = 0.3
warble_rate_hz = 1.5
[rungs.visual]
chromatic = 0.5
blur = 0.4

[full_fail]
enter_below = 0.15
exit_above = 0.25
hold_ms = 1500.0

[seam]
fade_ms = 30.0
rewind_beats = 4.0
rewind_drop_semitones = -30.0
pickup_beats = 2.0
lead_in_beats = 0.0
```

Rules the ladder keeps:

- **Rung parameters are absolute.** A deeper rung states the whole degraded state; it does not stack on the rung above.
- **Hysteresis is in the thresholds.** `enter_below` is lower than `exit_above`, so a noisy value at a boundary never flickers the world.
- **Protected buses.** Only `texture`, `world_voice` and `harmony` can be thinned or dropped. `foundation` and the two motif buses are never touched by gain or dropout. The low-pass applies to every non-motif bus, foundation included: filtering the whole world is the woozy intent, silencing its pulse is not.
- **Arming.** The ladder arms only once coherence first reaches `arm_above`; the world can only come apart after it has first cohered.
- **One writer.** The resolved `LadderParams` for the current rung is the single source of truth. The audio half is applied as idempotent Kira tweens on the mixer; the visual half rides on the frame to the post-processing stack.

## Full Fail and Reintegration

Below `full_fail.enter_below`, held for `hold_ms`, the reintegration sequencer takes over ([ADR 0014](https://github.com/chrischaps/Flint/blob/main/docs/adr/0014-reintegration-seam-on-one-clock-tick.md), reintegration seam mechanism). The state machine is `Playing → Failing → Reassembling → Playing`:

1. **Rewind.** For `seam.rewind_beats` the whole world spins down like a record played backwards, a playback-rate ramp on every stem landing at `rewind_drop_semitones`, mirrored visually. The gesture is measured in beats so it starts on a beat and ends exactly at the seam.
2. **Pickup.** In the last `pickup_beats` before the seam the lead bus plays the re-entry material winding up from the spin-down rate to full speed, arriving on the re-entry downbeat.
3. **Seam.** On the next reachable bar line the old timeline fades out over `fade_ms` (an envelope, not a cut) and every stem re-plays sample-locked from the previous re-entry section. The lead motif bus enters at full level; the rest enter at -60 dB. With `lead_in_beats` above 0 (validated 0..8, default 0) the ensemble re-enters that many beats *before* the checkpoint downbeat, so the player gets a "3, 4, go" of prep time.
4. **Reassembly.** Over the manifest's `reassembly_bars` the entering buses ramp in and the ladder runs in reverse, lerping from the deepest rung back to clean, so the world re-gathers as one thing.

Coherence is not reset. A player still absent after reassembly fails again, which is the designed loop; only the debounce restarts. Input is never interrupted and the judge is rewound at the seam.

## Audio Gradient and Haptics

Two optional drivers sit beside the ladder, both pure evaluators that feed the same single mixer writer:

- **Gradient** ([ADR 0024](https://github.com/chrischaps/Flint/blob/main/docs/adr/0024-error-driven-audio-gradient.md), error-driven audio gradient; `config/gradient.toml`). *Tune*: lean error drives the depth of a zero-mean pitch LFO on one degradable bus, so off the lean the voice wavers and on it the voice settles. *Sink*: at stick-neutral the mix thins by per-bus gain trims. Scripts are read-only toward audio by design; the gradient never goes through Rhai.
- **Haptics** ([ADR 0026](https://github.com/chrischaps/Flint/blob/main/docs/adr/0026-haptic-entrainment-architecture.md), haptic entrainment architecture; `config/haptics.toml`). Pre-beat tick, pulse-landing thump, rewind grind, pickup ticks. The driver is event-shaped: it never sees coherence or lean error, because a buzz-when-wrong reads as punishment. Motor writes happen in `flint-input-capture`'s rumble engine over direct XInput ([ADR 0025](https://github.com/chrischaps/Flint/blob/main/docs/adr/0025-rumble-through-direct-xinput.md), rumble spike direct XInput), fired early by a feel-tuned lead.

## Post-Processing Integration

The rung's visual half maps onto three [post-processing](post-processing.md) fields ([ADR 0021](https://github.com/chrischaps/Flint/blob/main/docs/adr/0021-ladder-visuals-through-the-post-stack.md), post-stack desaturation and blur mapping): `blur` becomes radial blur scaled by 0.6, `chromatic` and `desaturate` map 1:1. Each frame the session writes `authored + rung × scale` into any slot a script has *not* overridden, so script overrides win, preroll leaves the world untouched, and a ladder that recovers to clean restores the authored look. The F4 menu's "Freeze script post overrides" switch stops these stamps so panel edits stick while tuning.

## Scripts

Any session sets the music clock (`music_beat()`, `music_bar()`, `music_section()`, under [Keeping Time](#keeping-time)). A running chart session also publishes a `ConductedSnapshot` every frame and the `conducted_*` family in [Scripting](scripting.md) reads it ([ADR 0020](https://github.com/chrischaps/Flint/blob/main/docs/adr/0020-conducted-parameters-script-surface.md), conducted parameters script surface): `conducted_lean()`, `conducted_target()`, `conducted_next_target()`, `conducted_next_pulse()`, `conducted_coherence()`, `conducted_beat_phase()`, `conducted_bar()`, `conducted_section()`, `conducted_pulses()`, `conducted_cues()`, `conducted_desaturate()`, `conducted_blur()`, `conducted_chromatic()`, `conducted_reassembly()`, `conducted_rewind()`, `conducted_no_input()`, `conducted_preroll()`. With no session running the snapshot is neutral (coherence and reassembly 1.0, lookaheads effectively infinite), so a script binding `1 - conducted_coherence()` to fog shows nothing. The family is the `conducted` module, enabled only in a scene whose `music_session` has a chart (#698): in a scene without one a call is a script error saying the module is not enabled.

Scripts are read-only toward the session. Nothing in Rhai can change a bus gain, a rung, or the chart.

## Recording, Replay and Offline Render

Every judgment is logged, and the input stream can be recorded to `logs/sessions/<name>.session.jsonl`: one JSON header line (suite, chart, sample rate, both offsets, config snapshots) then one event per line, each stamped with its compensated suite sample. Because the stamp is already musical time, `flint music chart replay` feeds the identical judgment and coherence code with no clock, no audio and no gamepad, and produces the same numbers. Synthetic profiles (`perfect`, `late:<ms>`, `neglect`) generate a stream from the chart alone. `flint music render` plays a scripted `*.events.toml` (bus gain, low-pass and detune changes at `bar:N`, `beat:F` or `sample:N` times) through the real scheduler and mixer into a WAV, deterministically.

## Debug Surfaces

All of these are there only in a game that also has the `debug-hud` package (a standard one: on unless `[packages]` writes `debug-hud = false`) and never ship in the felt experience:

| Key | Surface |
|-----|---------|
| `` ` `` (backquote) | **Music Guide**: upcoming pulse, press and flick windows with a countdown, per-channel targets beside the live stick and trigger state (ADR 0035, music guide debug panel) |
| `\` (backslash) | **Manifest Map**: a full-width bottom strip of the whole suite, with sections, bar ruler, tempo changes, re-entry points, a playhead and this run's judged pulses and seams ([ADR 0037](https://github.com/chrischaps/Flint/blob/main/docs/adr/0037-manifest-map-timeline-panel.md)) |
| `F9` | **Force fail**: trigger the full rewind, seam and reassembly without playing down to it. Routed through the ordinary trigger path so it exercises the real failure code |

They are the `music_guide`, `manifest_map` and `music_force_fail` debug keys: an input config's [`[debug_keys]`](physics-and-runtime.md#debug-keys) moves them, and in a scene with no charted session (or where the game binds the key) they are ordinary keys.

With no gamepad visible, a debug-hud build arms a **keyboard fallback** ([ADR 0064](https://github.com/chrischaps/Flint/blob/main/docs/adr/0064-debug-keyboard-fallback-for-music-sessions.md), debug keyboard input fallback): arrow keys are `lean`, Space is `pulse`. Prototype verbs only; it is a plumbing check, not a feel surface.

## Workflow

The CLI harnesses form a pipeline; each is documented in the [Music CLI reference](../cli-reference/music.md):

1. `flint music validate` cross-checks manifest, chart and stem files.
2. `flint music play` plays the stems sample-locked with a console readout of position and per-bus state.
3. `flint music calibrate` records the player's median tap offset to `logs/latency/`.
4. `flint music chart play` runs the full reactive loop with live capture; `--window` adds wordless visual cues, `--record` writes a session file.
5. `flint music chart replay` re-judges a recorded or synthetic session headlessly.
6. `flint music render` renders a scripted session to WAV for listening tests and automated evidence.

Once the suite plays well in the harness, the `music_session` component brings the same session into `flint play`.

## Further Reading

- [Audio](audio.md): the `flint-audio` mixer and its buses, which the session shares a device with
- [Post-Processing](post-processing.md): the fields the ladder drives
- [Scripting](scripting.md): the `conducted_*` surface
- [Debug Panels](../guides/debug-panels.md): how the Music Guide and Manifest Map fit the panel system
