# Audio

> **Package:** `audio`, a standard package: a game has it unless its `[packages]` sets `audio = false`, which leaves out `audio_source`, `audio_trigger`, the `audio` script module and the mixer, and the `music` and `rhythm` packages that require it. A build with the package and without the `sound` build option plays silent ([Packages](packages.md)).

Flint's audio system provides spatial 3D sound via the `flint-audio` crate, built on [Kira](https://github.com/tesselode/kira) 0.11. Sounds can be positioned in 3D space with distance attenuation, played as ambient loops, or triggered by game events like collisions.

| On this page | |
|---|---|
| [How a sound reaches the speakers](#how-a-sound-reaches-the-speakers) | The path every sound takes |
| [Spatial Audio](#spatial-audio), [Ambient Loops](#ambient-loops), [Preloading](#preloading) | Sounds in a scene, and when their files load |
| [Mixer Buses](#mixer-buses) | A game's own buses, [a scene's own](#a-scenes-own-buses), [ducking](#ducking), [rooms and echoes](#rooms-and-echoes), [the player's own volume](#the-players-own-volume) |
| [Audio Schemas](#audio-schemas) | `audio_source` and `audio_trigger`, field by field |
| [Architecture](#architecture) | The types, and when in the frame each part runs |
| [Scripting Integration](#scripting-integration) | Playing, stopping and fading from a script; [sound names](#sound-names) |
| [Keeping time with the music](#keeping-time-with-the-music) | The audio clock |

## How a sound reaches the speakers

A sound starts in one of four ways, and all four end in the same mixer. The engine finds and decodes the file and, for a placed sound, works out its volume and pan from where the listener is. The sound then plays on a bus, `sfx` unless it names another. Every bus feeds the main track, where the master low-pass sits, and the main track feeds the device.

```mermaid
flowchart TB
    subgraph mixer["the mixer: kira on the desktop, an AudioWorklet in the browser"]
        direction TB
        bus["the sound's bus<br/>sfx unless it names another"] --> main["the main track<br/>the master low-pass"]
        stems["a music session's stems<br/>on the suite's own buses"] --> main
    end
    src["audio_source<br/>a sound on an entity"] --> eng
    trg["audio_trigger<br/>a sound on a collision, an interaction<br/>or a trigger volume"] --> eng
    scr["a script<br/>play_sound, play_sound_at"] --> eng
    ext["a player extension<br/>from Rust"] --> eng
    eng["the audio engine<br/>finds and decodes the file,<br/>places the sound for the listener"] --> bus
    main --> out(["the sound device"])
    class src,trg file
    class scr,ext you
    class eng,bus,main,stems pkg
```

<p class="diagram-key"><span class="file">a component in the scene</span><span class="you">your code</span><span class="pkg">the audio and music packages</span></p>

The mixer is one of three, and the engine above it is the same for each:

- **On the desktop** it is kira, on this thread's sound device.
- **In the browser** it is kira again, in a second small wasm that runs in an `AudioWorklet` on the browser's audio thread. The page sends it each sound once, as samples, and one batch of commands a frame. If the worklet can't start, the page mixes on its main thread.
- **With no device** (a headless machine, a capture, a build without the `sound` option) it is silent: sounds still load, so a missing file still warns, and nothing is heard.
- **In a playtest** (`flint playtest`) it is kira again with no device, mixed a frame's game time at a time: nothing is heard, but every sound plays for its length, so a script that waits on one is tested as it plays. See [Sound in a playtest](#sound-in-a-playtest).
- **In a stepped run** (`--frame-step`, which every `flint capture` take is) it is the playtest's mixer too, and a filmed take keeps what it mixed: see [Sound on film](#sound-on-film).

## Spatial Audio

Spatial sounds are attached to entities via the `audio_source` component. The sound's volume attenuates with distance from the listener (the camera, or a walker's eye: see [Where the listener is](#where-the-listener-is)):

- **min_distance** --- full volume within this radius
- **max_distance** --- silence beyond this radius
- **rolloff** --- the curve between them, `-60·r^rolloff` dB at `r` of the way: the default 2 holds a sound up and drops it near `max_distance`, as in a room; below 1 it falls away soon and carries far, as across open ground or water (a foghorn at 0.6). The same curve as `play_sound_at`'s `rolloff`

The listener position and orientation are updated each frame to match the first-person camera, so sounds pan and attenuate as you move through the scene.

### Where the listener is

There is one listener, and the player moves it every frame. Where it goes depends on who placed the camera:

| The scene | The listener |
|---|---|
| A first-person player (a `character_controller`) | The walker's eye, facing the way the walker looks |
| A vehicle's chase camera | The chase camera |
| No controller, and a script places the camera (`set_camera_position`) | The script's camera |
| No controller, and no script moves the camera | Where the scene's `[camera]` put it |
| A first-person player **and** a script that places the camera | Still the walker's eye, unless the script has called `set_listener_to_camera(true)` |

The last row is the one to know. A third-person camera is usually built this way, a script putting the camera behind a first-person walker, and there the ears belong on the character: the sound of what the character walks past, not of what the camera swings through. A cutscene, a tour, a fixed security-camera view or a photo mode wants the other: what the frame shows, heard from where it is drawn. One call says so:

```rust
fn on_init() {
    set_listener_to_camera(true);   // the ears go where the frame is drawn from, eye or no eye
}
```

It holds for the rest of the scene, and `set_listener_to_camera(false)` goes back to the rule above; the next scene starts with the rule. A shake or a lean (a script nudging the camera off the eye) is heard from the eye as before unless a script has said so. `listener_position()` reads where the ears stood as the frame began, `#{x, y, z}`. The [audio view](#seeing-the-sound) draws the listener as a small white sphere whenever it is not where the camera is, so a tour heard from the wrong place shows at a glance.

## Ambient Loops

Non-spatial sounds play on the main audio track at constant volume regardless of listener position. Set `spatial = false` on an `audio_source` to use this mode --- useful for background music, ambient atmosphere, and UI sounds.

### What a loop loops over

A looping `audio_source` (`loop = true`) plays the whole decoded sound, first sample to last, then starts again with nothing between: no crossfade, no silence, nothing trimmed. So a loop has to be authored to close on its own length. Its last sample should lead into its first the way any two neighbouring samples do. A loop that only closes after a fade, or that carries a tail of silence or reverb, clicks or gaps at every wrap.

What "the whole sound" means is exactly the samples the encoder was given. A Vorbis encoder ends a stream on a whole block, so its last packet decodes up to a few hundred samples past the source. Flint decodes gaplessly (#632): it reads the stream's last granule position and drops that excess, as ffmpeg does, so an OGG loop is as long as the WAV it was encoded from. Before #632 that padding played (64 to 832 samples, up to 19 ms, on plain `ffmpeg -c:a libvorbis` encodes), and since ffmpeg's own decode trims it, a check made with ffmpeg didn't show the gap. WAV and FLAC have no padding. MP3 encoders pad both ends, and how much of that can be trimmed depends on the file's headers; prefer OGG or WAV for loops.

## Preloading

At scene load the player loads every file named by an `audio_source` component, then preloads every audio file it finds under `audio/` (searching the scene directory, then its parent, the game root) so that `play_sound("audio/name.ogg")` from a script never stalls on decode. Each file is cached under its path from there, extension included (`audio/whoosh.ogg`); subfolders of `audio/` are not searched. See [Sound names](#sound-names). A scene with a large stem library pays for that in load time. Opt out per scene:

```toml
[scene]
name = "Silent Corridor"
preload_audio = false
```

With `preload_audio = false` only `audio_source` files load, and [music sessions](music-sessions.md) resolve their stems through their own path. The default is `true` ([ADR 0066](https://github.com/chrischaps/Flint/blob/main/docs/adr/0066-scene-audio-preload-opt-out.md), scene audio preload opt-out).

In the browser, and whenever a late bundle of audio arrives, nothing is decoded in one go: each sound joins a decode queue that the player works through 2 ms a frame, one packet at a time, autoplay sources above silence first and then the rest smallest first. An `audio_source` starts once its sound is decoded. A script's `play_sound` of a sound still queued decodes it on the spot if the file is 64 KB or less; a bigger one moves to the front of the queue and that play is skipped with a warning. The desktop decodes at scene load, as before.

## Mixer Buses

Every ordinary sound routes through a bus. Every game has two, `sfx` and `music`, both children
of Kira's main track, and a game adds its own in its `flint.toml`. (A running [music session](music-sessions.md) adds its own stem mixer, one bus per stem the suite names, on the same device; that mixer is owned by `flint-music`, not by `audio_source`, and is described on its own page.)

```toml
# flint.toml, beside [project]
[audio]
oneshots_per_sound = 4       # placed one-shots of one sound at once (the default)

[audio.buses.voice]          # under the main track
volume = 0.9

[audio.buses.ui]
parent = "sfx"               # turned down whenever sfx is
volume = 0.7

[audio.buses.music]          # a built-in bus takes a starting volume, not a parent
volume = 0.8
duck = { under = "voice", by_db = -9, attack = 0.08, release = 0.6 }

[audio.buses.radio]
parent = "sfx"
lowpass = 3000               # starts muffled: its own low-pass, Hz

[audio.buses.cave]
reverb = { mix = 0.4, feedback = 0.9, damping = 0.3 }   # a room

[audio.buses.hall]           # a room other buses' sounds are sent to
reverb = { mix = 1, feedback = 0.85 }
```

That table makes this tree. Each bus feeds its parent, and `sfx`, `music` and `voice` feed the main track:

```mermaid
flowchart TB
    ui["ui<br/>starts at volume 0.7"] --> sfx
    radio["radio<br/>low-pass 3000 Hz"] --> sfx
    cave["cave<br/>reverb 0.4"] --> main
    hall["hall<br/>reverb only"] --> main
    sfx["sfx<br/>the default: one-shots and sources<br/>that name no bus"] --> main
    music["music<br/>starts at volume 0.8"] --> main
    voice["voice<br/>starts at volume 0.9"] --> main
    main["the main track"]
    voice -. "while anything plays here,<br/>music dips 9 dB" .-> music
    class main,sfx,music pkg
    class voice,ui,radio,cave,hall file
```

<p class="diagram-key"><span class="pkg">every game has it</span><span class="file">declared in this flint.toml</span></p>

A bus's `parent` is another bus, or `master` (the default) for the main track; `volume` is where it starts, linear, 1 by default; `lowpass` is its own low-pass cutoff in Hz, from 10 to 20000 (open, the default); `reverb` and `echo` are [its room and its echo](#rooms-and-echoes). A bus's volume and its effects act on everything under it, its children's buses included. A mistake in the table (a parent that isn't a bus, a loop, an unknown key, a negative volume, a cutoff out of range, a duck under no bus, a reverb's feedback of 1) is an error naming `flint.toml` and the key, and the game keeps the buses it had. The game's buses are numbered after the built-in two, by name with each parent first, and are made in the mixer whether it runs on this thread or in the browser's worklet.

Opt a source into a bus in the scene:

```toml
[entities.score.audio_source]
file = "audio/theme_night.ogg"
bus = "music"
loop = true
autoplay = true
```

A script names a bus in `play_sound`'s options (`#{ bus: "voice" }`), turns one up or down by name with `set_bus_volume("voice", 0.5)` (`"master"` is the main track: `set_bus_volume("master", 0.5)` halves everything, the music's stems included) and muffles one with `set_bus_lowpass("sfx", 800)` (back with `20000`), and turns a room up with `set_bus_reverb("sfx", 0.4, 2)`. A name that is no bus is reported once: a sound plays on `sfx`, a send isn't made, and the `set_bus_*` calls change nothing. `flint check` warns of it first (`unknown-bus`), for an `audio_source.bus` and for a script's literal: a parameter named `bus`, or `bus` in `play_sound` and `play_sound_at`'s options.

`audio_buses()` lists every bus there is, a map each with its `name` and `parent` (`"master"` for the main track), in the mixer's order, so each comes after its parent. A mixer desk can draw its tree from it rather than from a copy:

```rhai
fn on_init() {
    for b in audio_buses() {
        log(`${b.name} feeds ${b.parent}`);
    }
}
```

### Fading a bus

Each of the three takes a fade in seconds as its last argument, as `set_sound_volume` does: `set_bus_volume("music", 0.0, 2.0)` takes the score out over two seconds, `set_bus_lowpass("sfx", 500, 1.5)` lowers the world under water, and `set_audio_lowpass(800, 0.4)` muffles the whole mix for a pause menu. Without one, the change takes a frame.

```rust
// The player dives: the world muffles over a second and a half while the
// score plays on clear, and comes back when they surface.
fn on_event(name, data) {
    if name == "dive" {
        set_bus_lowpass("sfx", 500, 1.5);
    }
    if name == "surface" {
        set_bus_lowpass("sfx", 20000, 0.8);
    }
}
```

The mixer runs the fade, here or in the browser's worklet, from one call: it never steps at the frame rate, and a slow frame doesn't stall it, as a script calling `set_bus_volume` every frame with its own ramp would. A volume fades evenly in decibels, so a fade to silence is half-way down (-30 of its -60 dB) half-way through. A low-pass glides evenly in pitch, not in hertz: from 20000 to 500 it passes 3200 half-way, where a glide in hertz would still be at 10250 and do all its muffling at the end. A fade multiplies with a duck and with the player's own volume, as a bus volume always has: a duck that turns in the middle of a fade takes its dip over its attack, and the fade still ends where and when it was going to.

### A scene's own buses

A project of many scenes, a set of demos say, may want a mix one scene needs and the others don't. That scene declares its buses in its own file, under the same keys:

```toml
# soundings.scene.toml
[audio.buses.world]

[audio.buses.bells]
parent = "world"
reverb = { mix = 0.25, feedback = 0.9 }

[audio.buses.signal]

[audio.buses.music]          # the project's bus: a volume, a low-pass, a duck
duck = { under = "signal", by_db = -12, attack = 0.08, release = 0.8 }
```

The scene's buses are laid over the project's as it loads, before its sources start and its scripts' `on_init`, and taken off when the next scene loads, so a scene after this one has only the project's. Its own buses are numbered after every other. A bus the project already has (`sfx` and `music` included) takes the scene's `volume`, `lowpass`, `duck`, `reverb` and `echo` and keeps its parent; when the scene goes, the bus gets back what it had when the scene came. `--music-volume` and `--sfx-volume` hold under a scene's volume for the built-in two, as under any the game sets. A sound still playing on one of the scene's buses at the change plays to its end. A scene's `[audio]` takes `buses` alone: `oneshots_per_sound` and `doppler` are the project's, in `flint.toml`. A mistake in the table is an error naming the scene file and the key (`flint check`'s `bad-buses`), and the scene plays on the project's buses. `flint check` holds each scene's `bus` fields, and its scripts' bus names, to that scene's buses; a script two scenes run may name a bus of either.

### Ducking

A bus with a `duck` dips while anything plays on its `under` bus, or on a bus under that one, and comes back once nothing does: `by_db` down (0 or less, -9 by default) over `attack` seconds (0.08), back over `release` (0.6). Only `under` is required. Music under dialogue is the usual one: a script plays its line on `voice` and the score makes room, with no fade written in the script that speaks.

The engine knows what it started on each bus, so a duck needs no metering: a script's sounds (until they end or are stopped), placed one-shots, an extension's or a trigger's one-shot (for its length), and `audio_source`s that are playing (not paused out of earshot or at volume 0). A line played at volume 0 still ducks; a loop an extension plays itself doesn't. The dip multiplies the volume the game asked for, so `set_bus_volume` while ducked keeps the dip, and it reaches the mixer as a bus volume, here or in the browser's worklet. A bus can't duck under itself, nor under a bus above or below it (its own sounds would duck it).

### Rooms and echoes

Every bus has a reverb and an echo, in both mixers, turned all the way down until the game turns them up. A bus's `reverb` in `flint.toml` says what room it is and how much of it is heard; its `echo`, what comes back off a wall:

| Key | Range | Default | What it is |
|---|---|---|---|
| `reverb.mix` | 0..1 | 0.3 | How much of what is heard is the room, at equal power: 0 none, 0.5 as much room as sound, 1 nothing but the room |
| `reverb.feedback` | 0..0.98 | 0.85 | How long the tail is (the table below) |
| `reverb.damping` | 0..1 | 0.3 | How fast the tail loses its highs: 0 a tiled hall, 0.6 a room full of coats |
| `echo.time` | 0.01..4 s | 0.4 | How long a sound takes to come back |
| `echo.feedback` | 0..0.95 | 0.35 | How much of each repeat comes round again: the first repeat is as loud as the sound (at `mix` 0.5), the next this much of that |
| `echo.mix` | 0..1 | 0.3 | As the reverb's |

On a bus the order is low-pass, echo, reverb, then the bus's volume, so a muffled bus has a muffled room and its echoes ring in it. A bus that declares no `reverb` has a hall at `mix` 0: `set_bus_reverb("sfx", 0.5)` gives it one. How long a tail takes to fall 60 dB, measured (`cargo run --release -p flint-audio-worklet --example space_bench`):

| `feedback` | 0.5 | 0.7 | 0.8 | 0.85 | 0.9 | 0.95 | 0.98 |
|---|---|---|---|---|---|---|---|
| damping 0 | 0.33 s | 0.63 s | 1.0 s | 1.4 s | 2.2 s | 4.4 s | 11 s |
| damping 0.3 | 0.29 s | 0.53 s | 0.85 s | 1.2 s | 1.8 s | 3.8 s | 9.6 s |

A longer tail isn't a louder room: a steady sound comes out of a room at `mix` 1 as loud as it went in, whatever its feedback, so `mix` alone says how wet a bus is.

A script turns them up and down, over a fade if it gives one:

```rust
fn on_enter_cave() {
    set_bus_reverb("sfx", 0.5, 1.5);   // the drips and footsteps ring
    set_bus_echo("voice", 0.25, 1.5);  // and shouts come back
}
fn on_leave_cave() {
    set_bus_reverb("sfx", 0, 2);
    set_bus_echo("voice", 0, 2);
}
```

**A send** shares one room among sounds on several buses, each as wet as it asks to be. `play_sound("drip", #{ send: "hall", send_volume: 0.4 })` plays the drip on `sfx` as always, dry, and the same drip on `hall` at 0.4 of its volume, where only the room is heard. A send is a second voice of the sound, started, stopped, faded and pitched with it. It plays at the sound's volume times `send_volume` (1 by default), times the volumes of the buses the sound goes through and the send doesn't, so muting `sfx` also silences what `sfx` sends. A placed sound's send loses half the decibels the sound does with distance: 15 dB off, the send is 7.5 down, so a far sound is more room than sound, and the send is silent where the sound is. The room is heard from everywhere; the send has no pan. An `audio_source` and an `audio_trigger` send the same way, with `send` and `send_volume` in their tables ([Audio Schemas](#audio-schemas)): a horn far out on the water can be a source again and still come back off the far shore.

```toml
[entities.horn.audio_source]
file = "audio/horn.ogg"
loop = true
max_distance = 400.0
rolloff = 0.7
send = "shore"        # a bus with an echo, as above
send_volume = 0.8
```

What a room costs, per bus, in one 128-frame quantum at 48 kHz (2,667 µs of sound), measured on an i7-13700KF:

| | Native (release) | The browser's worklet (its wasm, in Node 25) |
|---|---|---|
| A voice, for scale | 0.8 µs | 1.9 µs |
| Reverb, sound on its bus | 3.5 µs | 5.9 µs |
| Reverb, its bus gone quiet | 0.06 µs | 0.5 µs |
| Echo (1 s), sound on its bus | 0.12 µs | 0.7 µs |
| Either at `mix` 0 | 0.02 µs | |
| kira's own reverb / 1 s delay, always | 2.3 / 5.9 µs | |

A room or an echo isn't run while its mix is 0, and sleeps once its tail has fallen under -120 dB with nothing playing into it. Its memory (about 100 KB for a reverb, 375 KB a second of echo) is made the first time its mix goes above 0.


The CLI's flags scale the built-in two for the whole run, under every volume the game sets them to, and `--mute` silences the main track, over every bus a game declares, whatever a script sets:

```bash
flint play scene.toml --music-volume 0.8 --sfx-volume 1.0
flint play scene.toml --music-volume 0     # mute the score, keep the world
flint play scene.toml --mute               # nothing to the speakers; sounds still play
```

`flint capture` doesn't need it: a take's stepped run opens no sound device, so nothing plays on the wall clock, and the take keeps its sound instead (see [Sound on film](#sound-on-film)).

**Bus gain multiplies underneath per-sound volume.** A script crossfading
between two music beds keeps working at any bus gain.

### The player's own volume

A bus has a second volume, the player's: what a settings menu's "Music 40%"
slider sets. The mixer hears the game's volume times the player's, so a script
fading music to 0.5 under a player's 0.4 is heard at 0.2, and neither
overwrites the other: the fade can't undo the setting, and the slider never
moves the game's mix. A [duck](#ducking) comes on top of both: ducked, the bus is heard at
the game's volume times the player's times the duck's gain.

```rhai
// A settings menu's slider, 0..1
fn on_ui(id, event) {
    if id == "music_slider" && event == "change" {
        set_user_bus_volume("music", ui_get_value("music_slider"));
    }
}
fn on_init() {
    ui_set_slider("music_slider", user_bus_volume("music"));
}
```

`set_user_bus_volume(bus, volume)` takes 0 to 1 (a value outside is
clamped; a boost is the game's own volume) and is read back by
`user_bus_volume(bus)` on the same frame; a bus the player never set reads 1.
`"master"` is the main track, so one slider can set everything:
`set_user_bus_volume("master", 0.5)`.
The player keeps the setting between runs without the game saving it: it is
written half a second after the last change, at a scene transition and on
exit, and read at the next start before the first sound and before `on_init`.
It lives in the player's own config folder, beside the game's saves, as
`<config>/<game id>/audio.toml` (`%APPDATA%`, `~/.config` or
`~/Library/Application Support`; the id is `[project] id` in `flint.toml`),
or `<config>/flint/audio.toml` for a game with no id; in the browser it is the
`localStorage` entry `flint:/config/<game id>/audio.toml`. With `--save-dir`
it is that folder's `audio.user.toml`, and `flint playtest` keeps it in memory.
A saved bus the game no longer declares is kept, for the build that does.

```toml
# <config>/radio_play/audio.toml
[buses]
music = 0.4
```

The master low-pass applies to every bus, so `set_audio_lowpass` muffles the
entire mix — score included — which is what you want when the effect is
"something is between you and the world" rather than "the sfx got quieter".
A bus's own `set_bus_lowpass` is the other case: the world underwater while
the score plays on clear. A bus whose low-pass is open costs nothing; one
that is muffled costs about as much as a voice.

When the page holds the game (it is hidden, or paused by the browser), every bus under the main track fades out and comes back to the volume it was at.

## Music Sessions

A scene that carries a `music_session` component turns the audio engine into the host for a suite's stems, and with a chart for a rhythm game: the session opens on the **same** Kira manager the ordinary buses use ([ADR 0017](https://github.com/chrischaps/Flint/blob/main/docs/adr/0017-one-shared-audio-manager.md), shared audio manager), so the world's sounds and the suite's stems mix together and one master low-pass muffles both. For the length of a charted session the gamepad is handed to a 1 kHz capture thread that stamps every stick and button event with the audio clock ([ADR 0018](https://github.com/chrischaps/Flint/blob/main/docs/adr/0018-gamepad-handoff-and-inputstate-downsample.md), gamepad handoff).

> **While a charted session is active, only the lean stick and the pulse button reach `InputState`.** Every other gamepad control is consumed by the capture thread; keyboard input still flows through winit as normal. Scripts that need the pad for anything else during a chart should read the [conducted parameters](scripting.md#conducted-parameters-api) instead.

The component, its configuration files, the ladder and reintegration mechanics, and the six `flint music` subcommands that go with it are on the [Music Sessions](music-sessions.md) page.

## Audio Schemas

Two component schemas define audio behavior:

**audio_source** (`audio_source.toml`) --- a sound attached to an entity:

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `file` | string | | The sound's file, as a path from the scene's directory or from any directory above it up to the project root (`audio/fire.ogg`); see [where the engine looks](assets.md#where-the-engine-looks-for-a-file) |
| `volume` | f32 | 1.0 | Playback volume (0.0--2.0) |
| `pitch` | f32 | 1.0 | Playback speed/pitch (0.1--4.0) |
| `loop` | bool | false | Loop the sound continuously |
| `spatial` | bool | true | 3D positioned (uses entity transform) |
| `min_distance` | f32 | 1.0 | Distance at full volume |
| `max_distance` | f32 | 25.0 | Distance at silence |
| `rolloff` | f32 | 2.0 | The curve between `min_distance` and `max_distance`, as `play_sound_at`'s ([Spatial Audio](#spatial-audio)): 2 holds up and drops near the end, below 1 falls away soon and carries far. Read every frame, as `volume` is |
| `autoplay` | bool | true | Start playing on scene load; `false` waits for a script's `play_audio` |
| `bus` | string | `"sfx"` | Mixer bus: `"sfx"`, `"music"` or one declared in `flint.toml` or the scene ([Mixer Buses](#mixer-buses)). Any other name plays on `sfx` and is reported once ([Diagnostics while the game runs](schemas.md#diagnostics-while-the-game-runs)) |
| `doppler` | f32 | | Doppler factor, 0 to 10: 0 none, 1 physical. Unset, the project's `[audio] doppler`, 0 unless `flint.toml` says. See [Sounds that move](#sounds-that-move-and-doppler) |
| `send` | string | | A second bus the sound is sent to, a room's ([Rooms and echoes](#rooms-and-echoes)). A name that is no bus is reported once and the sound plays unsent |
| `send_volume` | f32 | 1.0 | How loud the send is: 1 as loud as the sound |
| `group` | string | | A group `stop_sound_group` stops it in, with the scripts' sounds of that group ([Finding what plays](#finding-what-plays)); `play_audio` starts it again |

**A script starts and stops a source.** `play_audio(entity)` starts its `audio_source` from the beginning, loop or one-shot, `autoplay` or not; one already playing starts over. `stop_audio(entity, fade)` stops it until the next `play_audio`. A click track or a line that should begin on cue is a source with `autoplay = false`, and `audio_position` reads from 0 from the first frame it is mixed:

```rhai
// [entities.click] audio_source = { file = "audio/click.ogg", loop = true, autoplay = false, spatial = false }
fn on_update() {
    if is_action_just_pressed("start") { play_audio(get_entity("click")); }
    if is_action_just_pressed("stop")  { stop_audio(get_entity("click"), 0.5); }
}
```

A source asked to play before it can (in the browser before Begin, while its sound is still loading, or spawned the same frame) starts as soon as it can.

**The listener follows the camera.** The player moves it to the camera's position and facing every frame (a first-person walker's eye while there is one, unless a script says otherwise: [Where the listener is](#where-the-listener-is)), so there is no listener component. (An `audio_listener` component used to be declared and nothing read it; #792 removed it, and a scene that still writes one gets an `unknown-component` warning. Delete the table.)

**audio_trigger** (`audio_trigger.toml`) --- event-driven sounds:

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `on_collision` | string | | Sound to play on collision start |
| `on_interact` | string | | Sound when the player presses `interact` within the entity's reach: its `interactable`'s `range` (3 m without one), while `enabled`. The same rule a script's `on_interact` is called by, so a sound and a script agree |
| `on_enter` | string | | Sound when entering a trigger volume |
| `on_exit` | string | | Sound when exiting a trigger volume |
| `volume` | float | 1.0 | Volume of each of the trigger's sounds |
| `pitch` | float | 1.0 | Playback rate of each of its sounds |
| `bus` | string | `"sfx"` | Mixer bus, as an `audio_source`'s |
| `min_distance` / `max_distance` | float | 1.0 / 25.0 | Full volume within the first, silent past the second |
| `rolloff` | float | 2.0 | How it fades between them: 2 holds up most of the way, under 1 falls fast and tails off |
| `impulse_volume` | [low, high] | | A collision at or under `low` (N s) plays nothing, at or over `high` plays at `volume`, and between in proportion to its impulse. Unset, every collision plays at `volume` |
| `pitch_spread` | float | 0.0 | Semitones either way each play may wander, seeded by the entity's name |
| `min_gap` | float | 0.0 | Seconds after a play before the trigger plays again; a collision too soft to play doesn't count |
| `max_same` | int | | How many of its sound may play at once, placed, before the oldest fades out: `play_sound_at`'s `max_same` ([How many of one sound play at once](#how-many-of-one-sound-play-at-once)). Unset, the project's number |
| `send` / `send_volume` | string / float | / 1.0 | A second bus each sound is sent to, as an `audio_source`'s |
| `group` | string | | A group `stop_sound_group` stops what it is playing in |
| `enabled` | bool | true | `false` plays nothing, read every frame: `set_field(id, "audio_trigger", "enabled", true)` switches it on from the next. A hit while it is off doesn't count for `min_gap` |

**A knock as hard as the hit.** The impulse is about the mass times the speed the contact took away, so a 1 kg ball dropped 2 m lands at about 10 N s. With `impulse_volume`, a sound is as loud as the impact was hard: a ball that keeps 70% of its speed each bounce is heard at 70% each time, even steps down in decibels, as a real bounce dies away, and the resting contact's last nudges fall under `low` and play nothing.

```toml
[entities.plate.audio_trigger]
on_collision = "knock"
impulse_volume = [0.2, 12.0]   # quiet below 0.2 N s, full from 12
pitch_spread = 0.5             # no two knocks quite alike
min_gap = 0.04                 # one knock, however many contact points
bus = "props"
max_distance = 12.0
```

**A trigger that waits for its moment.** A plate that should stay quiet until the tour reaches it is written `enabled = false`, and the station's script switches it on when it arrives, so the ball can rest on it from the start:

```rhai
fn arrive() {
    set_field(get_entity("glass_plate"), "audio_trigger", "enabled", true);
}
```

## Dynamic Parameter Sync

Audio source parameters (`volume`, `pitch` and `rolloff`) can be changed at runtime via `set_field()` and the engine automatically syncs changes to the playing audio each frame. This enables dynamic audio effects like engine RPM simulation or distance-based volume curves:

```rust
// Adjust engine sound pitch based on speed
let rpm_ratio = speed / max_speed;
set_field(engine_sound, "audio_source", "pitch", 0.5 + rpm_ratio * 1.5);
set_field(engine_sound, "audio_source", "volume", 0.3 + rpm_ratio * 0.7);
```

Changes are applied with a 16ms tween for smooth transitions (no clicks or pops).

## Scene Transition Behavior

When a scene transition occurs (via `load_scene()` or `reload_scene()`), all playing sounds are explicitly stopped with a short fade-out before the old scene is unloaded. This prevents audio bleed between scenes --- sounds from the previous scene won't continue playing into the new one.

## Architecture

The audio system has three main components:

- **AudioEngine** --- wraps Kira's `AudioManager`, handles sound file loading, listener positioning, and spatial track creation. Sounds route through spatial tracks for 3D positioning, or through a mixer bus for non-positional playback.
- **AudioSync** --- bridges TOML `audio_source` components to Kira spatial tracks. Discovers new audio entities each frame and updates spatial positions from entity transforms.
- **AudioTrigger** --- maps game events (collisions, interactions) to `AudioCommand`s that play sounds at specific positions.

The system implements the `RuntimeSystem` trait: the player calls its `update()` once a frame, not at the fixed physics rate, since audio doesn't need fixed-timestep processing. A game state with `audio: "pause"` skips it.

That update is one of several things the package does in a frame, each at a [stage](../architecture/frame.md#the-stages-of-tick) of the player's loop:

| Stage | What the audio package does there |
|---|---|
| `PreScripts` | Reads where each `audio_source` is in its sound and which script sounds still play, so `audio_position` and `is_sound_playing` answer for this frame. Runs paused or not |
| (the script command drains) | A script's `play_sound`, `stop_sound` and volume calls reach the engine |
| `Physics`, `PostPhysics` | Moves the listener to the camera: a first-person eye at the first, a script-driven camera at the second; after `set_listener_to_camera(true)`, the frame's final camera at the second, eye or no eye |
| `Sound` | Queues and decodes late sounds, plays the frame's triggers from its events, starts new sources and syncs their volume, pitch and position, updates the ducks. A state that pauses `audio` skips all of it but the decoding |
| `Sync` | Applies a script's master low-pass, once a frame |

## Graceful Degradation

`AudioManager::new()` can fail on headless machines or CI environments without an audio device. The engine wraps the manager in `Option` and silently skips audio operations when unavailable. This means scenes with audio components work correctly in all environments --- you just won't hear anything.

## Adding Audio to a Scene

```toml
# A crackling fire with spatial falloff
[entities.fireplace]
archetype = "furniture"

[entities.fireplace.transform]
position = [5.0, 0.5, 3.0]

[entities.fireplace.audio_source]
file = "audio/fire_crackle.ogg"
volume = 0.8
loop = true
spatial = true
min_distance = 1.0
max_distance = 15.0

# Background tavern ambience (non-spatial)
[entities.ambience]

[entities.ambience.audio_source]
file = "audio/tavern_ambient.ogg"
volume = 0.3
loop = true
spatial = false
```

Supported audio formats: OGG, WAV, MP3, FLAC (decoded with symphonia, gapless; see [What a loop loops over](#what-a-loop-loops-over)).

## Scripting Integration

Audio can be controlled from [Rhai scripts](scripting.md) using deferred commands. The script API produces `ScriptCommand` values that the player processes after the script update phase:

| Function | Description |
|----------|-------------|
| `play_sound(name)` | Play a non-spatial sound at default volume; returns its handle |
| `play_sound(name, volume)` | Play a non-spatial sound at the given volume (0.0--1.0) |
| `play_sound(name, opts)` | Play a non-spatial sound with options: `volume`, `pitch`, `looping`, `bus` (`"sfx"`, `"music"` or a bus the game or the scene declares), `group` (a name to stop it by), `send` and `send_volume` (a [send](#rooms-and-echoes) to a room's bus), each optional |
| `play_sound(name, volume, pitch)` | As above, with a pitch multiplier |
| `play_sound_at(name, x, y, z, volume)` | Play a spatial sound at a 3D position; returns its handle |
| `play_sound_at(name, x, y, z, volume, pitch)` | As above, with a pitch multiplier |
| `play_sound_at(name, x, y, z, opts)` | Play a spatial sound with options: `volume`, `pitch`, `looping`, `bus`, `group`, `send`, `send_volume`, `min_distance`, `max_distance`, `rolloff`, `doppler`, `max_same`, each optional. At most four placed one-shots of one sound play at once, unless `max_same` or the project says otherwise: see [How many of one sound play at once](#how-many-of-one-sound-play-at-once) |
| `play_sound_on(entity, name)` | Play a sound on an entity: placed where it is, and following it every frame until the sound ends; returns its handle. See [Sounds that move](#sounds-that-move-and-doppler) |
| `play_sound_on(entity, name, volume_or_opts)` | As above, at a volume or with `play_sound_at`'s options |
| `set_sound_position(handle, x, y, z)` | Move a placed sound a script started; one following an entity stops following it |
| `stop_sound(handle)` | Stop the sound that handle names |
| `stop_sound(name)` | Stop every sound a script started by that name |
| `stop_sound(handle_or_name, fade)` | As above, fading out over `fade` seconds |
| `set_sound_volume(handle, volume)` | Set a playing sound's volume (0.0--1.0) |
| `set_sound_volume(handle, volume, fade)` | Fade it there over `fade` seconds |
| `set_sound_pitch(handle, pitch)` | Set a playing sound's pitch, a playback-rate multiplier as `play_sound`'s is (2 is an octave up, 0.5 one down), held to 1/16..16 |
| `set_sound_pitch(handle, pitch, fade)` | Glide it there over `fade` seconds |
| `is_sound_playing(handle)` | Whether that sound is still playing, as the frame began: `true` from the frame after `play_sound` until it ends or is stopped |
| `playing_sounds()` / `playing_sounds(filter)` | The sounds scripts started that still play, as maps; a filter's `kind` lists `audio_source`s' and `audio_trigger`s' too. See [Finding what plays](#finding-what-plays) |
| `stop_sounds()` / `stop_sounds(filter)` | Stop every sound scripts started, or every one a filter matches (with an optional `fade`) |
| `stop_sound_group(group)` / `stop_sound_group(group, fade)` | Stop every sound started with that `group` option, and the `audio_source`s and `audio_trigger` sounds whose `group` it is |
| `audio_buses()` | Every [mixer bus](#mixer-buses), the project's and the scene's: an array of `#{ name, parent }` in the mixer's order, `parent` `"master"` for the main track |
| `set_bus_volume(bus, volume)` | Set a [mixer bus](#mixer-buses)'s volume by name (`"music"`, `"voice"`...): it scales every sound on the bus and on the buses under it; `"master"` scales everything |
| `set_bus_volume(bus, volume, fade)` | [Fade it there](#fading-a-bus) over `fade` seconds, evenly in decibels; `"master"` fades everything |
| `set_bus_lowpass(bus, cutoff_hz)` | Set a [mixer bus](#mixer-buses)'s own low-pass by name: `set_bus_lowpass("sfx", 800)` muffles the bus and the buses under it, nothing else; `20000` opens it |
| `set_bus_lowpass(bus, cutoff_hz, fade)` | Glide it there over `fade` seconds, evenly in pitch |
| `set_audio_lowpass(cutoff_hz)` | Set the master low-pass, which muffles the whole mix; `20000` opens it |
| `set_audio_lowpass(cutoff_hz, fade)` | Glide it there over `fade` seconds, evenly in pitch |
| `set_bus_reverb(bus, mix)` | Set how much of a [mixer bus](#rooms-and-echoes) is its reverb by name, 0..1: `set_bus_reverb("sfx", 0.4)`; the room is the bus's `reverb` in `flint.toml`, or a hall |
| `set_bus_reverb(bus, mix, fade)` | Fade it there over `fade` seconds |
| `set_bus_echo(bus, mix)` | Set how much of a mixer bus is its echo by name, 0..1; its time and feedback are the bus's `echo` in `flint.toml` |
| `set_bus_echo(bus, mix, fade)` | Fade it there over `fade` seconds |
| `set_user_bus_volume(bus, volume)` | Set [the player's own volume](#the-players-own-volume) for a bus (0..1), heard times the game's and saved for the next run |
| `user_bus_volume(bus)` | The player's own volume for a bus; 1 for one they never set |
| `play_audio(entity)` | Start the entity's `audio_source` from its beginning, a loop or a one-shot, `autoplay` or not; a playing one starts over. See [Audio Schemas](#audio-schemas) |
| `stop_audio(entity)` | Stop it, until the next `play_audio` |
| `stop_audio(entity, fade)` | As above, fading out over `fade` seconds |
| `audio_position(entity)` | Seconds into the sound the entity's `audio_source` is playing, wrapped for a loop, on the mixer's clock; `-1.0` before it has started and after it ends. See [Keeping time with the music](#keeping-time-with-the-music) |
| `audio_output_latency()` | How long after it is mixed a sound is heard, seconds, where the platform says (the browser); `-1.0` where it doesn't (the desktop) |
| `set_listener_to_camera(on)` | Whether the listener goes where the frame is drawn from even while a first-person player's eye is placed; for the rest of the scene. See [Where the listener is](#where-the-listener-is) |
| `listener_position()` | Where the listener stood as the frame began, `#{x, y, z}`; `()` with no sound |
| `audio_level()`, `bus_level(bus)`, `sound_level(handle)` | How loud everything heard, a bus or a script's sound was over the last frame, as the mixer measured it. See [Reading the mixer back](#reading-the-mixer-back) |
| `bus_volume(bus)`, `bus_lowpass(bus)`, `bus_duck_db(bus)` | What a bus is set to now: the game's volume, its low-pass in Hz, how far its duck has it down (dB, along the attack and release) |
| `sound_volume(handle)`, `sound_pitch(handle)`, `sound_position(handle)` | A script's sound's volume and pitch now, along their fades, and seconds into its file; `-1.0` for one that isn't playing |
| `sound_heard_pitch(handle)` | The rate the mixer plays a script's sound at: its pitch times its [Doppler](#sounds-that-move-and-doppler) shift; `-1.0` for one that isn't playing |
| `audio_level(entity)` | How loud the sound an entity's `audio_source` plays is (an `audio_trigger`'s sounds playing now, together), as the mixer measured it, and where it is made. See [A source's sound](#a-sources-sound-and-the-level-where-it-is-made) |
| `audio_volume(entity)`, `audio_pitch(entity)`, `audio_heard_pitch(entity)` | An `audio_source`'s volume and pitch as set, and the rate it is heard at, Doppler in it (a trigger's newest sound's); `-1.0` for an entity playing nothing |
| `sounds_playing()` | How many sounds are sounding, as the frame began: a script's, a source's or a trigger's (a music suite's stems are left out) |
| `sounds_playing(bus)` | How many play on a bus and the buses under it |
| `sounds_started()` / `sounds_started(name)` | How many sounds have started since the run began, or how many of that one, found by its name as `play_sound` finds it. For a [playtest's checks](#sound-in-a-playtest) |

```rust
// In a Rhai script:
fn on_interact() {
    play_sound("audio/door_open.ogg");                // Non-spatial
    play_sound_at("glass_clink", 5.0, 1.0, 3.0, 0.8); // Spatial; the bare stem finds audio/glass_clink.ogg
    play_sound_at("bell", 0.0, 30.0, 0.0,             // Heard across town
        #{ volume: 0.6, min_distance: 20.0, max_distance: 600.0, rolloff: 0.7 });
}
```

### Stopping, looping and fading

Every `play_sound` and `play_sound_at` returns a handle, a number the script keeps to name that sound later. A sound that plays once can be left to end. A loop plays until it is stopped, or until the scene ends: a transition stops every loop a script started, as it does the scene's `audio_source` loops.

```rust
let rain = 0;

fn on_trigger_enter(other) {
    // Fade in over two seconds: start silent, then ramp up
    rain = play_sound("rain_loop", #{ looping: true, volume: 0.0 });
    set_sound_volume(rain, 0.7, 2.0);
}

fn on_trigger_exit(other) {
    stop_sound(rain, 1.5);           // fade out and stop
}

fn on_interact() {
    stop_sound("alarm");             // every alarm a script started
}
```

`is_sound_playing(handle)` says whether a sound is still going, so a script can wait for one voice line to finish before it starts the next:

```rust
let lines = ["guide_hello", "guide_follow_me", "guide_mind_the_gap"];
let next = 0;
let speaking = 0;

fn on_update() {
    if next < lines.len() && !is_sound_playing(speaking) {
        speaking = play_sound(lines[next], #{ bus: "voice" });
        next += 1;
    }
}
```

- `is_sound_playing` reads what the mixer said as the frame began. It is `true` from the frame after `play_sound`, until the sound plays out or the frame after `stop_sound`; the frame a sound is started or stopped it still gives the answer from before the call. A loop is playing until it is stopped, even while faded to 0.
- It is `false` for a sound that never started: a name that finds no file, no sound device, a one-shot placed out of earshot, the web before Begin. It is `false` for a handle that was never given (`0`, `-1`, any other number) and always `false` in a headless capture (`flint render --scripts`), which has no sound. A playtest has one, on the game clock: there it answers as in play. On the web a one-shot's end is reckoned from its length, since the worklet reports only the voices it watches.
- `stop_sound(handle)` stops one sound. `stop_sound(name)` stops every sound a script started under that name, found the same way `play_sound` finds it (see [Sound names](#sound-names)). Neither touches `audio_source`s or trigger sounds.
- A stop, volume change or pitch change with no fade still takes 10 ms, so a cut doesn't click.
- `set_sound_pitch` changes the playback rate, so pitch and speed move together: a one-shot set to 2 plays out in half the time it had left, and `is_sound_playing` goes `false` when it does, on the web too. A glide moves the rate linearly. Speed heard as pitch is the use: a wind loop that rises with the player's speed.

```rust
fn on_update() {
    let v = get_velocity(self_entity());
    let speed = (v.x * v.x + v.y * v.y + v.z * v.z).sqrt();
    let rise = clamp((speed - 5.0) / 20.0, 0.0, 1.0);    // 5 to 25 m/s
    set_sound_pitch(wind, 1.0 + 0.4 * rise, 0.1);        // up to about six semitones
}
```
- A handle for a sound that has ended, was stopped, or never started (an unknown name, a one-shot placed out of earshot) does nothing and gives no warning.
- The options map's loop key is `looping`. `loop` is a Rhai keyword, so `#{ loop: true }` doesn't parse. An unknown key or a value of the wrong type is ignored, and the script gets one warning per function and key; a `bus` that names no bus plays on `sfx`, with one warning from the engine.
- A placed loop starts even when the listener is out of earshot, so it is heard when the listener comes back. A placed one-shot out of earshot isn't started at all.
- The desktop and the browser behave the same: the handle reaches kira on the desktop, and the worklet's mixer on the web.

### How many of one sound play at once

At most **four** placed one-shots of one sound play at once. A fifth `play_sound_at` of that sound fades the oldest still playing out over 50 ms, so it doesn't click, and starts. A hail of identical impacts (drips, creaks, footsteps, bullet hits) comes in bursts, and by the fifth the first has mostly died away: four voices cost a quarter of forty, and sound the same.

- The count is by sound, whatever the pitch: one sample played as eight notes is eight of one sound. An impact that varies its pitch a little is still counted, which is the cap's point.
- `play_sound` (not placed) has no cap, nor has a placed loop. A sound the cap faded out reads `false` from `is_sound_playing` from the next frame.
- `max_same: n` in `play_sound_at`'s options is room for `n` of that sound, this one included, a whole number from 1. A sound that is an instrument wants it: a bell rung as a row of notes 0.2 s apart, each ringing 2.6 s, is eight voices of one sound, and at four the fifth stroke cuts the first bell's tail.
- `[audio] oneshots_per_sound = n` in `flint.toml` is the number for a call with no `max_same` (4 unsaid). `flint check` refuses 0, a fraction or a word there.
- A call's own number is the one it plays under: a sound played with `max_same: 2` while six of it ring leaves this one and the newest before it.

```rhai
// A carillon from one sample, at the tower: each stroke is the next note
// of the scale, and every bell rings to its end.
let note = [1.0, 1.122, 1.26, 1.335, 1.498, 1.682, 1.888, 2.0][stroke % 8];
play_sound_at("bell", 0.0, 30.0, 0.0,
    #{ pitch: note, max_same: 8, min_distance: 20.0, max_distance: 600.0, rolloff: 0.7 });
```

```toml
# flint.toml: a game whose sounds are mostly notes
[audio]
oneshots_per_sound = 8
```

An `audio_trigger` takes its own `max_same`, else the project's number, as an extension's `AudioEngine::play_oneshot_at(..)` does. A glass plate whose last small bounces come faster than its plink rings wants `max_same = 8`. The cap shows in the perf readout as `stolen`.

### Finding what plays

A loop plays until something stops it, so a script that drops its handle (a variable set to `()`, a list rebuilt, a station left by another path) would leave it playing for good. The engine keeps account of every sound this run's scripts started, so nothing is lost with the handle:

- `playing_sounds()` lists them, oldest first, each a map `#{ handle, name, bus, group, looping, placed, seconds, owner }`: the name and bus as played, `group` as the options gave it (`()` for none), `seconds` since it started, and `owner` the entity whose script started it. `playing_sounds(filter)` keeps the ones a map matches, by any of `bus`, `name` (by stem: `"rain"` matches `audio/rain.ogg`), `group`, `looping` and `placed`.
- A filter's `kind` lists the sounds the scene plays too: `"source"` (each `audio_source` with a sound started), `"trigger"` (each `audio_trigger`'s sound still playing), `"all"`, or `"script"`, the default, so a filter without it means what it always did. A source's or a trigger's map has `kind`, `entity` (which [`audio_level(entity)`](#a-sources-sound-and-the-level-where-it-is-made) reads it by), `name` (its file), `bus`, `group` (its component's, `()` for none), `looping`, `placed` and `culled` (a loop paused out of earshot), and `()` for `handle`, `seconds` and `owner`; a script's has `kind: "script"` and `entity: ()`.
- `stop_sounds(filter)` stops what the same filter matches, with an optional `fade` key; `stop_sounds()` stops every sound scripts started. A filter without a `group` touches no `audio_source` or trigger sound; one with a `group` stops those of that group too, as `stop_sound_group` does.
- A `group` option names the sounds a place or a moment owns, and `stop_sound_group(group, fade)` stops them all without any handle:

```rust
fn enter_dock() {
    play_sound("rain_loop", #{ looping: true, group: "dock" });
    play_sound("wind_loop", #{ looping: true, group: "dock", volume: 0.5 });
}

fn leave_dock() {
    stop_sound_group("dock", 1.0);   // whatever still holds the handles
}
```

A scene's sounds join a group with a `group` key in their table: an `audio_source` of the group stops with it (until `play_audio`), and so does whatever an `audio_trigger` of the group is playing. One call then leaves a station quiet, its scripted loops, its sea and its plinks together. `playing_sounds()` still lists only what scripts started.

The list is read as the frame began, as `is_sound_playing` is. A playtest keeps the account too, so a test script can say that no loop outlives its scene (`flint playtest --test-script`):

```rust
fn on_update() {
    if total_time() >= 10.0 {
        let left = playing_sounds(#{ looping: true });
        test_assert(left.is_empty(), `loops left playing: ${left.map(|s| s.name)}`);
        test_pass();
    }
}
```

A hot reload of a script stops, over a quarter second, the loops whose handles its state held and no longer holds, and any loop its new top level started under a name the script already had. A loop the script never kept a handle to, such as an ambience it started and let go, plays on. The list is empty in a capture and with no sound device.

### Sounds that move, and Doppler

`play_sound_at` places a sound at a point. `set_sound_position(handle, x, y, z)` moves it later, and `play_sound_on(entity, name, opts)` hangs it on an entity, which carries it along every frame until it ends. Either way it pans and fades from where it is now. A thrown thing that whistles, a line spoken by someone walking, an engine loop a script starts: none of these has to be written into the scene first.

```rust
let engine_hum = 0;

fn on_init() {
    // Follows the kart wherever it drives, a third of a semitone flat as it passes
    engine_hum = play_sound_on(get_entity("kart"), "engine_loop",
        #{ looping: true, volume: 0.6, doppler: 1.0, max_distance: 80.0 });
}

fn on_event(name, data) {
    if name == "whistle" {
        let w = play_sound_at("whistle", data.x, data.y, data.z, #{ doppler: 1.0 });
        // ...and set_sound_position(w, x, y, z) as the stone flies
    }
}
```

**Doppler** raises a sound's pitch while it and the listener close on each other, and lowers it while they part: the cue that says "that went past". It is the physical shift, `(c - v_listener) / (c - v_source)` with `c` the speed of sound (343 m/s) and each speed the part of a velocity along the line between them, times the sound's `doppler` factor: 0 is none, 1 is physical, 2 doubles the speeds heard. A source passing at 20 m/s is heard about 6% higher coming (a semitone) and 5.5% lower going.

- Set it per sound (`doppler` in `play_sound_at` / `play_sound_on`'s options, or an `audio_source`'s field), or for the whole project in `flint.toml`; a sound that names none takes the project's, which is 0 unless it says:

  ```toml
  [audio]
  doppler = 1.0
  ```

- Velocities come from where the listener and each sound are frame to frame, smoothed over about a quarter of a second, so a body stepped at 60 Hz under a 144 Hz frame doesn't warble. A move faster than half the speed of sound in one frame is a jump (a teleport, a respawn, a camera cut), not motion, and nothing is heard across it. `reset_style_history()`, the script's word for a cut, also forgets how everything moved.
- The shift is held to an octave either way. `set_sound_pitch` sets the pitch the shift multiplies; `audio_source.pitch` is the same. `sound_pitch(handle)` and `audio_pitch(entity)` read that pitch; `sound_heard_pitch(handle)` and `audio_heard_pitch(entity)` read the rate the mixer plays at, the shift in it, as sent this frame (the mixer is there within a frame), so a plot of a pass is the engine's smoothing, its octave limit and its jump rule as heard, not the formula again.
- A loop played on an entity stops (fading over 0.1 s) when the entity is despawned; a one-shot plays out where the entity was last. `set_sound_position` on a sound that follows an entity stops it following. A sound on a bus (`play_sound`) has no place, so neither call moves it.
- A placed one-shot out of earshot still isn't started, even on an entity heading for the listener.

### Reading the mixer back

The mixer measures what it plays. `bus_level(bus)` is how loud a bus was over the last frame, where it leaves for its parent: after its volume (the game's, the player's, a duck, a hold) and its low-pass, echo and reverb, with the buses under it. `sound_level(handle)` is a script's sound's own output, after its volume, pitch and panning (a placed sound's distance and ears), before its bus. `audio_level()` is everything heard, after the master low-pass. Each is a map, `#{peak, rms, peak_left, peak_right, rms_left, rms_right}`: linear, 1 being full scale, `peak` the louder side's largest sample and `rms` both sides' together. A VU meter wants `rms`, a clip light `peak`.

```rust
// A meter per bus, in dB, under whatever the game is doing to them
// (voice is the bus the flint.toml under Mixer Buses declares)
fn on_draw_ui() {
    let y = 40.0;
    for bus in ["music", "voice", "sfx"] {
        let rms = bus_level(bus).rms;
        let db = if rms > 0.0 { max(20.0 * rms.log(10.0), -60.0) } else { -60.0 };
        let duck = bus_duck_db(bus).round().to_int();
        draw_rect(20.0, y, 200.0 * (1.0 + db / 60.0), 12.0, #{ color: "#7fd1ff" });
        draw_text(230.0, y - 2.0, `${bus} ${db.round().to_int()} dB  duck ${duck}`, 12.0, #{ color: "#ffffff" });
        y += 20.0;
    }
}
```

`rms.log(10.0)` is the base-10 logarithm; anything quieter than -60 dB, silence too, reads -60, where the bar is empty. Write the base: `log` of one value is the script's logger, `log(message)`, which prints the level and gives back nothing.

`set_bus_volume("music", 0.25)` drops music's meter by 12 dB the frame after, and so does a [duck](#ducking) as it takes the bus, which `bus_duck_db("music")` follows down its attack and back up its release. A lamp or a lip-flap reads `sound_level` of the sound that drives it. `bus_volume`, `bus_lowpass`, `sound_volume`, `sound_pitch` and `sound_position` read what the mixer holds now, a fade or a glide part way along; `sounds_playing()` counts what plays (scripts' sounds, `audio_source`s, triggers' and one-shots'), and `sounds_playing(bus)` what plays on a bus and the buses under it, counted the same way.

Every reader answers as the frame began, like `is_sound_playing`. The desktop and the browser measure the same way: kira meters each bus, the main track and each sound it plays, and in the browser the worklet's mixer puts the levels in the report it already sends, so a level there is at most one report (about 21 ms) old. A [playtest](#sound-in-a-playtest) mixes on the game clock and measures as play does. A run with no sound (`flint render --scripts`, the web before Begin) measures nothing and reads silence; a bus that isn't one reads silence, -1.0 (`bus_volume`, `bus_lowpass`) or 0, with one warning. A [music session](music-sessions.md)'s stems play on buses of its own under the main track: `audio_level` hears them, `bus_level("music")` doesn't.

### A source's sound, and the level where it is made

An `audio_source` and an `audio_trigger` play without a handle, so they are read by their entity. `audio_level(entity)` is the source's sound as the mixer measured it, the same map as `sound_level` at the same point (after its volume, pitch and panning, before its bus); for a trigger, the sounds it plays now, together. `audio_volume`, `audio_pitch` and `audio_heard_pitch` read the rest. An entity playing nothing reads silence and -1.

Both `sound_level(handle)` and `audio_level(entity)` carry two more keys, `source_peak` and `source_rms`: how loud the sound is **where it is made**, before distance, ears and bus. It is the sound's own file over the stretch the last frame mixed, up to where the mixer's playhead is, times the volume set, so it is the same at any distance (a placed sound past its `max_distance` reads silence in the mix and its level here). A lamp on a buoy, a mouth that opens with a voice and a VU needle on a radio want this one; none wants to fade as the camera backs away.

```rust
// The buoy's lamp burns with its bell, near or far
fn on_update() {
    let bell = audio_level(get_entity("buoy"));
    set_material_emissive(get_entity("buoy"), "lamp", 1.0, 0.8, 0.4, 6.0 * bell.source_rms);
}
```

A loop a source pauses out of earshot (past 1.1 times its `max_distance`) isn't playing, so it reads silence there too. A trigger whose entity has no place plays its sound unplaced, and that one isn't read back.

### Sound names

A sound is cached under its file's path from the folder that holds its `audio/`, extension included: `audio/door_open.ogg`. The preload reads every `audio/` the scene can see ([beside the scene, beside each directory above it up to the project root, then the engine's](assets.md#where-the-engine-looks-for-a-file)), and a nearer file hides a farther one of the same file name. That full name always works. A name that isn't cached as written tries `audio/<name>`, then `audio/<name>.ogg`, `.wav`, `.flac` and `.mp3`, in that order, so `"door_open"`, `"door_open.ogg"` and `"audio/door_open.ogg"` all play the same file. A sound cached under exactly the name given wins over the search (one an extension loaded as `"blip"` is `"blip"`), and two files that share a stem want the full path, since the search takes the first extension it finds.

A name nothing cached is looked for, the first time it is played, the way an `audio_source.file` is: a path from the scene's folder or from any folder above it up to the project root, then each `audio/` on the way, then the engine's ([where the engine looks](assets.md#where-the-engine-looks-for-a-file)). So `play_sound("../sfx/door.ogg")` plays a file outside every `audio/`, and so does any sound with `preload_audio = false`. The file is kept under the name as written. A small one is decoded and plays at once; a large one (a song) misses that first play and is decoded over the next frames, so preload what must sound the first time. `flint check` holds a script's sound strings to this same search, so a sound the check passes is one the player finds, and one it reports (`missing-file`, with the paths tried) plays nothing. A file beside the script, or in some other asset folder, is in neither.

A name that finds nothing plays nothing. The warning names the nearest cached sound, by file stem first:

```text
WARN script: play_sound error: AudioError("Sound not cached: whosh (nearest: \"audio/whoosh.ogg\")")
```

An extension's `flint_audio::player::audio(ctx.resources)` resolves names the same way.

A placed sound is at full volume within `min_distance` and silent past `max_distance`. Between them it is `-60·r^rolloff` dB, where `r` is how far the listener is along the way from one to the other. The default `rolloff` of 2 holds a sound up most of the way and drops it near `max_distance`, which suits a small room. A sound heard across open ground wants a rolloff below 1: it falls away soon after `min_distance` and then tails off slowly, close to a real sound's inverse-distance fade. For example, `rolloff: 0.6` between 32 m and 1250 m stays within 1.5 dB of `(32/d)^1.2` out to 300 m.

Sound names match files in the `audio/` directory. All `.ogg`, `.wav`, `.mp3`, and `.flac` files there are loaded at startup; a path to a file elsewhere is loaded on its first play (see [Sound names](#sound-names)).

## Sound in a playtest

`flint playtest` runs the player's frames with no window and no sound card, but not with no sound. Its mixer is kira with nothing on the other end, rendered a frame's game time at a time: handles are real, a one-shot plays for its length over its pitch, a loop plays until it is stopped, a fade takes its time, a bus ducks under another, and an `audio_source`'s `audio_position` moves with game time. So sound logic can be tested as it plays: a script that queues voice lines on `is_sound_playing` starts each on the frame the last one ends, half a second apart for half-second lines, and two runs report the same bytes.

The report counts what the sound did, under `sound` (the account [below](#seeing-the-sound), which a playtest now fills as play does): sounds `started`, `peak_voices`, each sound's own counts under `sounds` (by the name it is kept under, `audio/bell.ogg`), `by_bus`, `ducks` (how many times each bus went down), `playing` (what was still sounding at the end), and the `unknown_sounds` and `unknown_buses` it was asked for. The text says it in `[sound]` lines:

```text
PASS scenes/belfry.scene.toml: ended by test_pass at 2.817 s, 170 frames
  checks 0 of 0 held; assertions 3 places, 0 failed; script errors 0; warnings 0 at load, 0 while running
  [sound] 9 sounds started, 4 at once at most; 0 past their max distance, 0 stolen by the cap, 0 still decoding
  [sound] by bus: music 1, sfx 8
```

A sound named that is nowhere is silent in play and a warning nobody hears; under `--strict` it fails the run. A test script reads the counts as the run goes:

```rust
// playtests/belfry.rhai
fn on_update() {
    if total_time() > 2.8 {
        test_assert(sounds_started("bell") == 8, "the carillon rang eight bells a row");
        test_pass();
    }
}
```

A sound ends at the game time its length runs out. kira's own word for it comes a frame later (it marks a sound stopped once its resampler has let go of the last frame, one to three samples on), so the playtest's mixer goes by the sound's length, as the browser's does. A still or a strip (`flint render --scripts`) has no sound.

## Sound on film

A run with `--frame-step` mixes on the game clock as a playtest does, with no sound device: nothing reaches the speakers, and every frame mixes exactly its step of sound. So a sound started on a frame is in the mix from that frame, whatever the machine's speed, and `audio_position`, `is_sound_playing` and a sound's end are game time. A script needs no "filmed" mode to keep its lamps with its bells: the clocks it reads are already the film's.

`--sound-out FILE` writes that mix as a WAV when the run ends (32-bit float, stereo, 48 kHz), heard from the camera. `flint capture` passes it for every take, so a take is its frames and `sound.wav`:

```
captures/soundings/05_carillon/main/frame_0001.png ...
captures/soundings/05_carillon/main/sound.wav
```

`--encode mp4` muxes the sound in as AAC, frame 1 and the first sample both at time 0; `--verify` captures twice and compares the two WAVs sample for sample, as it compares the frames; `--no-sound` leaves the sound out of both.

## Keeping time with the music

A picture that moves with its music needs the music's own clock. Adding up `delta_time()` is not it: the sum is clamped at 250 ms a frame and paced to the display while the sound runs on the device's clock, so a hitch separates them for good, and on the web an `audio_source` whose sound is in the late bundle starts at a moment no script can see. `audio_position(entity)` asks the mixer instead: seconds into the sound that entity's `audio_source` is playing, wrapped for a loop.

```rust
let music = -1;

fn on_init() {
    music = get_entity("music");
}

fn on_draw_ui() {                      // runs paused or not
    let at = audio_position(music);    // -1.0 until the sound has started
    if at < 0.0 { return; }
    let latency = audio_output_latency();
    let heard = if latency > 0.0 { at - latency } else { at };
    let sixteenth = ((heard / 0.125).floor().to_int() + 16) % 16;  // 120 bpm
    // ... light what this sixteenth holds
}
```

It is `-1.0` until the sound has been mixed: on the web, that is once the late bundle's sound is in and the worklet has played it, so a game needs no platform check. It holds still while the sound is paused, comes back to `-1.0` when a one-shot source ends, and is read every frame whether or not the game is paused (a loop plays on under a pause menu), so `on_draw_ui` sees it move.

Where the number comes from:

- **Desktop:** kira's handle, which moves once per device callback (its position is where the callback's last 128-frame chunk began). A small clock in `flint-audio` (`clock::PlayClock`) runs it on at the sound's pitch between callbacks and eases toward each new value, so it moves every frame and never steps backwards by a jitter. After a stall it snaps back to the sound. In a simulated ten minutes it stays within one callback plus 20 ms of the sound.
- **Web:** the worklet's mixer reports each watched voice every 1024 frames (about 21 ms), stamped with the `AudioContext`'s `currentTime` at the start of the quantum it describes. The page's own `currentTime` trails those stamps, so it keeps the audio clock itself: the offset from `performance.now()` to the report that crossed fastest, following the clocks' slow drift and taken afresh only when several reports in a row say it jumped (the context slept). A busy main thread delays reports but doesn't move that clock. A report arrives only for a voice that has been mixed.

`audio_output_latency()` is the time from mixing to hearing: the browser's `baseLatency + outputLatency`. Show `audio_position(e) - audio_output_latency()` to light what is heard rather than what is being mixed. kira's desktop stream doesn't say what its device adds, so there it is `-1.0` and a game keeps its own estimate.

[`flint-examples/audio_clock.scene.toml`](https://github.com/chrischaps/flint-examples/blob/main/audio_clock.scene.toml) lights four pads from a looping click track: Space stalls the frame for 500 ms and E pauses, and the pads stay on the clicks while the summed `delta_time()` shown above them falls behind.

## Seeing the sound

A mix that is wrong is hard to hear as wrong: a loop that nobody stopped is masked by the one beside it, and a one-shot refused for distance is silence, which is also what success sounds like far away. Three things show it.

**The Audio panel (F3).** In any scene with a source, a trigger or a script. From the top: the voices the mixer runs, how many are paused, and the most sounds there have been at once. The buses as the tree they are, each in its colour, with the game's volume, the player's, its duck, its low-pass, and a bar for its level (bright: what reaches the listener through the buses above it). While a duck is down, its cell counts the decibels as they dip (`-7.5 of -12 dB`). Then every sound playing: its file, the entity or the part of the game that asked for it (`script`, `trigger`, `game`), its volume and pitch, how far off it is and the gain distance leaves it, and `paused` in grey when it is out of earshot. Last, what was let go and every name asked for that is no sound or no bus.

**The audio view.** `--debug-mode audio` on `flint play` and `flint-player`, and the panel's **Draw the audio view**, draw the sound in the world:

| Drawn | Means |
|-------|-------|
| A solid sphere | `min_distance`: full volume inside it |
| A dashed sphere | `max_distance`: silent past it |
| A solid line from the listener | What is heard, brighter the louder |
| A dashed line | What is too far to hear |
| Grey | A source paused because nobody can hear it |
| A cross, fading over two seconds | A one-shot that played |
| A red X | One refused: the listener was past its `max` |
| An amber X | One stolen by the cap on one sound's placed one-shots |
| A small white sphere | The listener, where it is when that is not the camera: a walker's eye while a script flies the camera (see [Where the listener is](#where-the-listener-is)) |

Each is in its bus's colour, the one the panel shows. `flint render <scene> --debug-mode audio` draws the scene's sources as authored, heard from the still's camera, and says how many are within earshot. It runs no game, so a sound a script places isn't in it.

**The report.** A run that asked for a sound says so at its end:

```text
[sound] 214 sounds started, 19 at once at most; 3 past their max distance, 1 stolen by the cap, 0 still decoding
[sound] unknown sounds: "bel" x2
[sound] unknown buses: "muzic" x1
```

The same figures, with each sound's own, by bus, and the ducks, are `sound` in `flint play --perf-report`'s file and in the report of `flint playtest` (`--report`, `--json`). A playtest mixes on the game clock ([Sound in a playtest](#sound-in-a-playtest)), so its sounds start there as in play, its `audio_source`s and triggers included. A run with no mixer at all (a machine with no sound device) counts its scripts' plays as `unheard` and still names a misspelled sound or bus.

## From Rust: Player Extensions

A game that wraps the player in its own binary reaches the same engine from Rust through `ExtensionCtx::audio` ([ADR 0084](https://github.com/chrischaps/Flint/blob/main/docs/adr/0084-extensions-reach-the-audio-engine.md)). It plays sounds with no script in between, chooses each placed sound's falloff, sets the bus volumes, and loads sounds it makes in memory (samples, or encoded bytes) rather than from files under `audio/`. A sound loaded there can be played by scripts and `audio_source`s by its name. See [Player Extensions: Sound](../guides/player-extensions.md#sound).

## Further Reading

- [Scripting](scripting.md) --- full scripting API including audio functions
- [Animation](animation.md) --- animation system that can trigger audio events
- [Physics and Runtime](physics-and-runtime.md) --- the game loop and event bus that drives audio triggers
- [Schemas](schemas.md) --- component and archetype definitions
