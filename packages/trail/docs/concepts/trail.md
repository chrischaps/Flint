# Trails

> **Package:** `trail`, a feature package: a game has the `trail` component and the `trail` script module only when its `[packages]` lists `trail` (`flint package add trail`, then `flint build`; [Packages](packages.md)).

A trail is a ribbon of light an entity leaves behind as it moves: a comet's
tail, a blade's arc, a fighter's contrail, the path a ship has flown. Give
an entity a `trail` and move it; the ribbon follows.

```toml
[entities.comet.trail]
color = [3.0, 1.6, 0.6, 1.0]      # over 1 glows under bloom
color_end = [1.0, 0.2, 0.05, 0.0]
width = 0.5
lifetime = 1.2                    # seconds from color to color_end
```

The ribbon always faces the camera. Each point fades from `color` and
`width` at the entity to `color_end` and `width_end` over `lifetime`
seconds, then goes. Every field is read each frame, so a script's
`set_field` or a tween changes a trail as it is drawn. `flint schema trail`
lists every field.

## Paths that stay

`keep = true` keeps the points past their `lifetime`, at `color_end` and
`width_end`, until `clear_trails()` or the scene ends: the whole path
flown, as a thread. Give `color_end` an alpha and `width_end` a width, or
the kept path is there but unseen. `brightness` multiplies every ribbon an
entity has laid, kept ones too, so one number fades a whole path.
`min_pixels` holds the ribbon to a least width on screen however far away,
so a thread stays a thread from across the scene.

A ribbon holds at most `max_points` points (4096 unless set). Past it the
oldest go, a chunk at a time, so a kept path loses its start; the run says
so once for the entity, and the F3 Trails panel names it.

## How points are laid

A point is laid every `spacing` metres. With `max_spacing` over `spacing`,
a point is laid only once the path has left its straight line by half a
`spacing`, or run `max_spacing`: a long straight costs two points, and a
turn is laid where it was flown. A trail lays at most one point a frame;
between points its end follows the entity smoothly. An entity put
somewhere else at once (more than 600 metres in one frame) starts a new
ribbon rather than drawing a line across the scene; `cut_trail(entity)`
does that by hand. A hidden entity, or one with `emitting = false`, lays
none, and its ribbon fades as it would.

Trails run on the game clock: a paused game's ribbons hang where they were.

## Fog, styles and blending

`blend = "additive"` (the default) adds light and never darkens;
`"alpha"` covers what is behind, for smoke. Either way a ribbon in a
fogged scene is fogged at its own depth, so a far one fades into the fog
as the hills behind it do, and a styled scene's styles see it where it is
drawn ([Post-processing](post-processing.md)).

## Scripts

The `trail` module is enabled in a game with the package.

| Function | Does |
|---|---|
| `cut_trail(entity)` | Ends the entity's ribbon where it is; its next move starts another |
| `clear_trails()` | Removes every ribbon in the scene, kept ones too |
| `set_trail_reveal(until)` | Draws every ribbon only up to the points laid by game time `until`: the fight so far, played back. Negative draws everything again |
| `set_trail_reveal(until, glow)` | The same, the last `glow` seconds before `until` brightened |
| `trail_time()` | The game time the trails were last fed at: the newest point's |
| `trail_points()` | How many points every ribbon holds together |

## Capturing trails

A trail is laid frame by frame, so a still at time T needs the frames
before it: `flint render --script-time T` steps the scene's scripts and
trails to T, and `[scene] prewarm = <secs>` (or `flint play --prewarm`)
opens a scene with its ribbons already laid. `flint capture` plays each
take stepped, so its trails are the same every run (`--verify` checks it),
and a frame capture keeps the ribbons as they were drawn, so
`flint frame replay` draws them again.

## Limits

A ribbon is flat colour: no texture scrolls along it. It faces the camera,
so a mark lying flat on the ground (a tyre's) is not yet one. Trails are
not kept in a save: they are what play draws, and a game that keeps a
flown path keeps its points itself.

## Cost

A scene holds every ribbon in one buffer, 20 bytes a point, drawn as one
strip per 64 points. Each camera leaves out the strips it can't see, and
draws a far or straight strip at every second, fourth, ... point (up to
every 32nd, keeping its ends) while the points it leaves out lie within a
quarter of a pixel of the line drawn through the rest. A ribbon's cost is
then mostly the pixels it covers. Fifteen kept trails of 16,000 points
each, all on screen, cost about 0.5 ms of the scene pass at 1920x1080 on
an integrated GPU, from 0.74 (#2366; the bench is
`packages/trail/examples/bench/kept_trails.scene.toml`).
