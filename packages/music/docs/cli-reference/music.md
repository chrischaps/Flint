# Music Commands

> **Package:** `music`, a feature package: a game's `flint` has `flint music validate`, `play` and `render` only when its `[packages]` lists `music = "*"`. `flint music calibrate`, `flint music chart` and `validate`'s rhythm contract (`--chart`, `--rhythm`, a suite with `[reintegration]`; refused, naming rhythm, in a build without it) are the `rhythm` package's, which brings `music` with it ([Packages](../concepts/packages.md)).

`flint music` and its subcommands drive the rhythm system described in [Music Sessions](../concepts/music-sessions.md). They work on a **suite manifest** (`*.suite.toml`), a **chart** (`*.chart.toml`) and the optional tuning files under `config/`; see [File Formats: Music Session Files](../formats/overview.md#music-session-files) for the file grammar.

The usual order is: validate the suite, play it raw to hear the stems, calibrate the player's latency, play the chart live, replay the recording headless to reproduce judgment, and render a scripted session to WAV for listening or CI.

```mermaid
flowchart TB
    v["flint music validate<br/>checks the manifest, the stems, a chart"] --> p["flint music play<br/>the stems alone, to hear them"]
    p --> c["flint music calibrate<br/>the player taps to the beat"]
    c --> lat["logs/latency/<br/>the median tap offset"]
    lat --> cp["flint music chart play<br/>the chart live, with the gamepad"]
    cp --> sess["logs/sessions/NAME.session.jsonl<br/>the recorded input, with --record"]
    sess --> cr["flint music chart replay<br/>the same judgment, headless"]
    cr --> jl["logs/judgment/replay.jsonl<br/>and a WAV, with --render"]
    v --> r["flint music render<br/>a suite and an event script, offline"]
    r --> wav["a WAV"]
    class v,p,c,cp,cr,r pkg
    class lat,sess,jl,wav file
```

<p class="diagram-key"><span class="pkg">a command</span><span class="file">a file it writes</span></p>

Two files carry one step's result to the next: the calibration that `chart play` reads so judgment is measured against what the player heard, and the recorded session that `chart replay` judges again. `render` needs only a valid suite, so it stands beside the rest.

| Command | What it does |
|---------|--------------|
| `flint music validate <manifest>` | Check a suite manifest, its stems and an optional chart |
| `flint music play <manifest>` | Play the stems sample-locked, no judgment |
| `flint music calibrate <manifest>` | Tap-to-beat latency calibration |
| `flint music chart play <manifest> --chart <chart>` | Play a chart live with gamepad capture |
| `flint music chart replay <manifest> --chart <chart>` | Replay a session through judgment, headless |
| `flint music render <manifest> -o out.wav` | Render a scripted session to WAV |

Until #709 these were top-level commands: `validate-suite`, `play-suite`, `calibrate`, `play-chart`, `replay-chart` and `render-suite`. The old names ran for one release, each printing its new spelling, and are unknown commands since #1141: write `flint music ...`. The rumble spike that sat beside them is an example program now ([below](#the-rumble-spike)).

Every command takes `--base-dir <path>`: the directory the manifest's file paths are relative to (default: the current directory). Reports and logs land under that directory's `logs/`.

## `flint music validate`

Check a suite manifest, and optionally cross-check a chart against it.

```bash
flint music validate music/prototype.suite.toml
flint music validate music/prototype.suite.toml --chart music/prototype.chart.toml --no-assets
```

| Flag | Default | Description |
|------|---------|-------------|
| `<manifest>` | (required) | Path to the suite manifest (`.suite.toml`) |
| `--chart <path>` | (none) | Chart to cross-check: channels, pulse kinds, interpolation modes, beats inside the suite |
| `--no-assets` | `false` | Skip the asset pass (stem file existence, sample rate, duration) |
| `--base-dir <path>` | cwd | Manifest path root |
| `--rhythm` | `false` | Hold the suite to the rhythm contract even without `[reintegration]` or a chart |

A suite that only plays music (any buses, named as it likes, no `[reintegration]`) is checked against the general contract. One that declares `[reintegration]`, or is given `--chart` or `--rhythm`, is also held to the rhythm contract: the six buses, the seam and a judgment window per section ([The rhythm contract](../concepts/music-sessions.md#the-rhythm-contract)). The `OK` line says which (`, rhythm contract`) and counts the buses.

Validation is shape-tolerant: unknown channels or pulse kinds parse fine and are reported here rather than rejected at load.

## `flint music play`

Play a validated suite's stems on its buses, sample-locked, with no chart and no judgment. This is the "does the music itself work" check.

```bash
flint music play music/prototype.suite.toml --bars 8
```

| Flag | Default | Description |
|------|---------|-------------|
| `<manifest>` | (required) | Path to the suite manifest (`.suite.toml`) |
| `--bars <n>` | (to the end) | Stop after this many bars |
| `--base-dir <path>` | cwd | Manifest path root |

## `flint music calibrate`

Tap-to-beat latency calibration. Plays the suite's beat grid, collects the player's taps, and writes the median offset to `logs/latency/calibration-*.toml`. Later `music chart play` sessions read the offset so judgment is measured against what the player heard, not what the clock said.

```bash
flint music calibrate music/prototype.suite.toml --taps 24
```

| Flag | Default | Description |
|------|---------|-------------|
| `<manifest>` | (required) | Path to the suite manifest (`.suite.toml`) |
| `--taps <n>` | `16` | Number of taps to collect |
| `--base-dir <path>` | cwd | Manifest path root |

## `flint music chart play`

Play a suite against its chart with live gamepad capture. This is the development harness for the whole reactive loop: coherence, the disintegration ladder, the seam and reintegration, the audio gradient and haptics. A gamepad is expected; input is captured on a dedicated 1 kHz thread using the XInput backend.

```bash
flint music chart play music/prototype.suite.toml --chart music/prototype.chart.toml
flint music chart play music/prototype.suite.toml --chart music/prototype.chart.toml \
  --window --record take_03 --ladder config/ladder.toml --input-map full
```

| Flag | Default | Description |
|------|---------|-------------|
| `<manifest>` | (required) | Path to the suite manifest (`.suite.toml`) |
| `--chart <path>` | (required) | Beatmap chart for the suite |
| `--base-dir <path>` | cwd | Manifest path root |
| `--bars <n>` | (to the end) | Stop after this many bars |
| `--config <path>` | `config/coherence.toml` if present | Coherence config TOML |
| `--lean-mode <mode>` | `arrival` | Lean judgment: `arrival` (be at each target on its beat, roll freely between) or `track` (follow the curve continuously) |
| `--ladder <path>` | `config/ladder.toml` if present | Disintegration ladder TOML |
| `--gradient <path>` | `config/gradient.toml` if present, else inert | Error-driven audio gradient TOML |
| `--haptics <path>` | `config/haptics.toml` if present, else no rumble | Haptics TOML |
| `--input-map <map>` | `prototype` | Physical-to-verb mapping: `prototype` (left stick = lean, South / R2 = pulse) or `full` (adds sway on the right stick, trigger pressure, press onsets and flicks) |
| `--record <name>` | (none) | Record the input session to `logs/sessions/<name>.session.jsonl` |
| `--window` | `false` | Open a bare visual window that absorbs keystrokes from gamepad-to-keyboard mappers and shows wordless cues. Console output continues underneath |
| `--spike-input-secs <n>` | (none) | Run the input-granularity spike for `n` seconds and exit, with no audio. Sweep the stick: it reports the capture's reads (`receipt`, through `source`) and gilrs's own (`driver`), in milliseconds between reads that saw a change |

If the input backend sees no gamepad the command warns loudly at startup rather than recording a silent session. The player's debug keyboard fallback (arrows = lean, Space = pulse) applies only to `flint play` scenes with a `music_session` component, not to this command.

## `flint music chart replay`

Replay a recorded or synthetic session through judgment, fully headless. The same recording replayed twice produces the same judgment log, which is what makes the feel work reviewable.

```bash
# Reproduce a recorded take
flint music chart replay music/prototype.suite.toml --chart music/prototype.chart.toml \
  --session logs/sessions/take_03.session.jsonl

# Synthetic player, 40 ms late on everything, with reactive audio rendered to WAV
flint music chart replay music/prototype.suite.toml --chart music/prototype.chart.toml \
  --synthetic late:40 --ladder config/ladder.toml --render out/late40.wav
```

| Flag | Default | Description |
|------|---------|-------------|
| `<manifest>` | (required) | Path to the suite manifest (`.suite.toml`) |
| `--chart <path>` | (required) | Beatmap chart for the suite |
| `--base-dir <path>` | cwd | Manifest path root |
| `--session <path>` | (none) | Session file to replay. Conflicts with `--synthetic` |
| `--synthetic <profile>` | (none) | Synthesize a session instead: `perfect`, `late:<ms>` or `neglect` |
| `--config <path>` | the session's recorded snapshot | Coherence config TOML |
| `--lean-mode <mode>` | `arrival` | `arrival` or `track`; must match the run being reproduced (judgment-log headers record it) |
| `--ladder <path>` | `config/ladder.toml` if present | Disintegration ladder TOML. With `--render`, makes the render reactive (the full fall-and-reintegration loop) |
| `--gradient <path>` | `config/gradient.toml` if present, else inert | Error-gradient TOML, applied inside the reactive render only |
| `--out <path>` | `logs/judgment/replay.jsonl` | Judgment log output path |
| `--save-session <path>` | (none) | Also save the replayed event stream as a session file (useful after `--synthetic`) |
| `--render <path>` | (none) | Also render the suite audio over the replayed span to this WAV |

## `flint music render`

Golden image suites (`*.goldens.toml`) have their own command, `flint goldens`; see [Golden Suites](../guides/headless-rendering.md#golden-suites). The flags below are the music suite's only.

Render a scripted suite session to a 32-bit float stereo WAV, offline and deterministic. The event script schedules bus gain, low-pass and detune changes on bars or beats, so a whole arrangement can be auditioned or diffed without playing it.

```bash
flint music render music/prototype.suite.toml --script music/intro.events.toml -o out/intro.wav
flint music render music/prototype.suite.toml -o out/full.wav --duration-bars 32 --status-every beat
```

| Flag | Default | Description |
|------|---------|-------------|
| `<manifest>` | (required) | Path to the suite manifest (`.suite.toml`) |
| `-o`, `--output <path>` | (required) | Output WAV path |
| `--script <path>` | (none) | Event script (`*.events.toml`) of scheduled bus changes and markers |
| `--base-dir <path>` | cwd | Manifest path root |
| `--duration-bars <n>` | length of the longest stem | Render this many bars. Conflicts with `--duration-seconds` |
| `--duration-seconds <s>` | (none) | Render this many seconds |
| `--status-every <unit>` | `bar` | Status line cadence: `bar` or `beat` |
| `--chunk-frames <n>` | `128` | Processing chunk size in frames, which is also the scheduling granularity |

## The rumble spike

Fire the gamepad's force-feedback motors, time the command paths, and write the report beside the audio-latency and input-granularity spikes in `logs/latency/`. Used to characterise a controller before enabling haptics ([ADR 0025](https://github.com/chrischaps/Flint/blob/main/docs/adr/0025-rumble-through-direct-xinput.md)).

It is an experiment rather than a tool a game needs, so since #709 it is an example program in `flint-input-capture`, run from the engine checkout (the old `spike-rumble` command, which ran it for one release, is gone since #1141):

```bash
cargo run -p flint-input-capture --example spike_rumble
cargo run -p flint-input-capture --example spike_rumble -- --no-feel --base-dir path/to/game
```

| Flag | Default | Description |
|------|---------|-------------|
| `--base-dir <path>` | cwd | Directory whose `logs/latency/` receives the report |
| `--no-feel` | off | Skip the operator-felt tick / thump / grind demo; timing only |
