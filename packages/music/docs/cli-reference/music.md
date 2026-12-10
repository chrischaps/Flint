# Music Commands

> **Package:** `music`, a feature package: a game's `flint` has `flint music validate`, `play` and `render` only when its `[packages]` lists `music = "*"`. `flint music calibrate`, `flint music chart` and `validate`'s rhythm contract (`--chart`, `--rhythm`, a suite with `[reintegration]`) are the `rhythm` package's, which the engine doesn't carry: it lives in its own repository, [chrischaps/flint-rhythm](https://github.com/chrischaps/flint-rhythm), and brings `music` with it ([Charts: the rhythm package](#charts-the-rhythm-package)).

`flint music` and its subcommands work on a **suite manifest** (`*.suite.toml`) and the stems it names, described in [Music Sessions](../concepts/music-sessions.md); see [File Formats: Music Session Files](../formats/overview.md#music-session-files) for the file grammar.

The usual order is: validate the suite, play it raw to hear the stems, and render a scripted session to WAV for listening or CI.

```mermaid
flowchart TB
    v["flint music validate<br/>checks the manifest and the stems"] --> p["flint music play<br/>the stems alone, to hear them"]
    v --> r["flint music render<br/>a suite and an event script, offline"]
    r --> wav["a WAV"]
    class v,p,r pkg
    class wav file
```

<p class="diagram-key"><span class="pkg">a command</span><span class="file">a file it writes</span></p>

| Command | What it does |
|---------|--------------|
| `flint music validate <manifest>` | Check a suite manifest and its stems |
| `flint music play <manifest>` | Play the stems sample-locked, no judgment |
| `flint music render <manifest> -o out.wav` | Render a scripted session to WAV |

Until #709 these were top-level commands: `validate-suite`, `play-suite` and `render-suite`. The old names ran for one release, each printing its new spelling, and are unknown commands since #1141: write `flint music ...`.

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
| `--chart <path>` | (none) | Chart to cross-check: channels, pulse kinds, interpolation modes, beats inside the suite (the rhythm package's rules) |
| `--no-assets` | `false` | Skip the asset pass (stem file existence, sample rate, duration) |
| `--base-dir <path>` | cwd | Manifest path root |
| `--rhythm` | `false` | Hold the suite to the rhythm contract even without `[reintegration]` or a chart (the rhythm package's rules) |

A suite that only plays music (any buses, named as it likes, no `[reintegration]`) is checked against the general contract. One that declares `[reintegration]`, or is given `--chart` or `--rhythm`, is also held to the rhythm contract: the six buses, the seam and a judgment window per section ([The rhythm contract](../concepts/music-sessions.md#the-rhythm-contract)). The `OK` line says which (`, rhythm contract`) and counts the buses. The rhythm contract's rules are the rhythm package's, handed to `validate` when a game's `flint` is built with it; a `flint` without it refuses a rhythm suite, `--chart` and `--rhythm` (exit 2), naming the package and where it lives, rather than pass the suite half-checked.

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

## Charts: the rhythm package

A chart (`*.chart.toml`) is judged against the music by the `rhythm` package, the first package the engine doesn't carry (#2175). It lives in [chrischaps/flint-rhythm](https://github.com/chrischaps/flint-rhythm), with its crates, its docs and its tests, and a game brings it in by its source:

```toml
[packages]
music = "*"
rhythm = { version = "^0.1", git = "https://github.com/chrischaps/flint-rhythm" }
```

`flint build` fetches it at the newest release the line admits, builds a `flint` and player with it, and writes `flint.lock`. That `flint` has `flint music calibrate` (tap-to-beat latency calibration), `flint music chart play` (a chart live, with 1 kHz gamepad capture) and `flint music chart replay` (a recorded or synthetic session through judgment, headless), and holds `music validate` to the rhythm contract. Their pages are the package's: `docs/cli-reference/rhythm.md` in its repository.

An engine-only `flint` names the package wherever a game reaches for it: `flint check` on a scene whose `music_session` writes `chart` (or another of the ten rhythm fields) is `unlisted-package`, naming where rhythm lives and the line to write; `rhythm = "*"` in `[packages]` is one error whose hint is that line; and the player plays a charted session as music, unjudged, saying so once.
