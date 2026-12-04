# Particles

> **Package:** `particles`, a standard package: a game has it unless its `[packages]` sets `particles = false`. Without it a scene's emitters emit nothing, said once at its entry, and `flint check` names the package for a `particle_emitter` or `particle_effect` in a project that leaves it out. The renderer's particle pipeline is the kernel's ([Packages](packages.md)).

Flint's particle system (`flint-particles`, `packages/particles/`) provides GPU-instanced visual effects: fire, smoke, sparks, rain, dust, magic — any effect made of hundreds or thousands of small, short-lived elements. Since [ADR 0068](https://github.com/chrischaps/Flint/blob/main/docs/adr/0068-particle-effect-assets-and-deterministic-sim.md) it has two authoring paths, a deterministic simulation that headless renders can step, and its own editor.

![Campfire effect: flames, embers, puffs and smoke from one asset](../images/particles-campfire-scene.png)

## On this page

| Section | What it covers |
|---|---|
| [Two Ways to Author](#two-ways-to-author) | An inline emitter on an entity, or a reusable effect file |
| [How It Works](#how-it-works) | The path from a component to a draw, and which clock steps it |
| [Ranges and Curves](#ranges-and-curves), [Emission Shapes](#emission-shapes), [Motion and Forces](#motion-and-forces), [Bursts](#bursts) | What an emitter can say |
| [Prewarm](#prewarm) | An effect, or a whole scene, that opens already running |
| [Sub-emitters](#sub-emitters), [Variations: `extends`](#variations-extends) | Emitters that feed or start from each other |
| [Rendering](#rendering), [Budget and Performance](#budget-and-performance) | Blend modes, sorting, textures and the caps |
| [Component Schema](#component-schema) | Every field of `particle_effect` and `particle_emitter` |
| [Scripting Integration](#scripting-integration) | The `particle` module's functions |
| [Headless Verification](#headless-verification), [Recipes](#recipes) | Checking an effect with `flint render`, and starting points |

## Two Ways to Author

| | Inline `particle_emitter` | Effect asset + `particle_effect` |
|---|---|---|
| Where it lives | On a scene entity | `particles/<name>.particles.toml` beside the scene, beside any directory above it up to the project root, or in the engine: [the one search rule](assets.md#where-the-engine-looks-for-a-file) |
| Emitters | One | Any number, simulated together |
| Curves, forces, bursts timeline, sub-emitters | No (start/end values only) | Yes |
| Reuse | Copy the block | Reference by name from any scene; `play_effect` from scripts |
| Editor | Scene inspector | `flint edit fx.particles.toml` — see the [Particle Editor guide](../guides/particle-editor.md) |

Both paths share one parser and one set of defaults, so anything an inline emitter accepts, an asset emitter accepts too.

### Inline emitter

```toml
[entities.campfire]
[entities.campfire.transform]
position = [0, 0.2, 0]

[entities.campfire.particle_emitter]
emission_rate = 40.0
max_particles = 200
lifetime_min = 0.3
lifetime_max = 0.8
speed_min = 1.5
speed_max = 3.0
direction = [0, 1, 0]
spread = 20.0
gravity = [0, 2.0, 0]
size_start = 0.15
size_end = 0.02
color_start = [1.0, 0.7, 0.1, 0.9]
color_end = [1.0, 0.1, 0.0, 0.0]
blend_mode = "additive"
shape = "sphere"
shape_radius = 0.15
```

### Effect asset

[`flint-examples/particles/campfire.particles.toml`](https://github.com/chrischaps/flint-examples/blob/main/particles/campfire.particles.toml), trimmed:

```toml
name = "campfire"
seed = 7

[[emitters]]
name = "flames"
emission_rate = 40.0
lifetime = [0.3, 0.8]             # scalar or [min, max]
speed = [1.5, 3.0]
gravity = [0, 2.0, 0]
blend_mode = "additive"
size = { keys = [ { t = 0.0, v = [0.12, 0.12] }, { t = 0.3, v = [0.16, 0.2] }, { t = 1.0, v = [0.02, 0.02] } ], interp = "smooth" }
color = { keys = [ { t = 0.0, v = [1.0, 0.7, 0.1, 0.9] }, { t = 0.6, v = [1.0, 0.25, 0.0, 0.7] }, { t = 1.0, v = [0.4, 0.0, 0.0, 0.0] } ] }
angular_velocity = [-90, 90]

[emitters.shape]
kind = "cone"
radius = 0.15
angle = 10.0

[[emitters.forces]]
kind = "noise"
strength = 1.2

[[emitters]]
name = "embers"
emission_rate = 0.0
lifetime = [1.0, 2.5]
on_death = { emitter = "puff", count = 1, inherit_velocity = 0.2 }

[[emitters.bursts]]
time = 0.0
count = [3, 6]
cycles = 0          # 0 = repeat forever
interval = 1.5

[[emitters]]
name = "puff"       # rate 0: only ever fed by dying embers
emission_rate = 0.0
lifetime = 0.4
```

Place it in a scene:

```toml
[entities.fire]
[entities.fire.transform]
position = [0, 0.15, 0]
[entities.fire.particle_effect]
effect = "campfire"
```

Unknown keys in an asset are a load error (typos fail loudly). A missing `name` falls back to the file stem. A load error names the file, the emitter (`emitters[3]` when it has no name) and the key, with the forms the value takes, one line for each problem in the file:

```
fireworks.particles.toml: emitter "rocket_gold" size: is not a form this key takes (expected a number, `[w, h]`, `{ start = .., end = .. }` or `{ keys = [{ t = .., v = .. }, ..] }`)
```

An inline `particle_emitter` is held to the same reader by `flint validate` and `flint check`: a key the emitter doesn't read (`emision_rate`) and a value it can't use (`color = "orange"`, a zero `lifetime`, `shape = "donut"`) are `bad-emitter` errors naming the entity and the key, with the nearest key or the forms the value takes as the hint. While the game runs, the same mistakes are a warning naming both, and the emitter is never replaced by a default one: a bad value set at run time leaves it as it was, and one that is bad when the scene loads makes no emitter until the table is fixed. A key it doesn't read is left out and the rest plays.

## How It Works

An emitter on an entity, an effect an entity names and an effect a script plays all become the same thing: an effect instance, simulated on the CPU and drawn by the package's own render feature.

```mermaid
flowchart TB
    em["particle_emitter<br/>on a scene entity"] --> inst
    fx["particles/NAME.particles.toml"] -- "named by" --> ref["particle_effect<br/>on a scene entity"]
    fx -- "named by" --> play["play_effect<br/>from a script"]
    ref --> inst
    play --> inst
    inst["an effect instance<br/>one pool of particles per emitter<br/>one seeded random stream per emitter"]
    inst --> step["step<br/>spawn, gravity and damping, forces,<br/>curves, deaths, sub-emitter spawns"]
    step --> pack["pack<br/>each emitter's particles in its sort order<br/>64 bytes a particle"]
    pack --> up["upload<br/>one storage buffer, one write a frame"]
    up --> draw["draw in the Scene pass<br/>one instanced draw per emitter<br/>after the blended meshes"]
    class em,fx,ref,play file
    class inst,step,pack pkg
    class up,draw gpu
```

<p class="diagram-key"><span class="file">what a scene or script names</span><span class="pkg">the particles package, on the CPU</span><span class="gpu">GPU work</span></p>

- **An instance** belongs to an entity, or to the handle `play_effect` returned. It owns one pool per emitter. Nothing is an ECS entity, so an emitter can own thousands of particles cheaply.
- **The step** integrates particles on the CPU (gravity, exponential damping, forces, curves) and removes the dead. It also picks up a component a script changed ([Live Fields](#live-fields)).
- **The pack** sorts each emitter's particles by its `sort` and writes them into one shared buffer. In the player it happens once the frame's camera is final.
- **The draw** is one instanced draw per emitter with particles alive: order-dependent blends far-to-near by emitter distance, additive last.

The simulation is **deterministic**: every emitter has its own RNG seeded from the effect seed, the owning entity's name and the emitter index, and instances step in a fixed order. The same steps always give the same particles. What differs between hosts is the size of a step:

| Host | How it steps |
|---|---|
| `flint play`, `flint-player` | Once a frame, by the frame's delta time, at the `Animation` stage ([A Frame, Start to Finish](../architecture/frame.md#the-stages-of-tick)). A game state whose `particles` policy is `pause` skips it. `--frame-step` makes every frame's delta the same |
| `flint render --particle-time`, `--time` | Fixed 1/60 s steps up to the time asked for |
| A [prewarm](#prewarm) | Fixed 1/60 s steps |
| The [effect editor](../guides/particle-editor.md) | Fixed 1/120 s steps, replayed from 0 on every scrub |

So two renders at the same time are byte-identical, which is what makes particle work reviewable by agents.

## Ranges and Curves

Asset fields that vary over a particle's life or per particle accept several spellings:

| Spelling | Meaning |
|---|---|
| `lifetime = 1.0` | Constant |
| `lifetime = [0.5, 1.5]` | Random in the range at birth |
| `size = 0.2` | Constant over life, `[0.2, 0.2]` (per-axis values use `[w, h]`) |
| `size = { start = [0.1, 0.1], end = 0 }` | Linear ramp; either end, like any size, a number or `[w, h]` |
| `size = { keys = [ { t = 0.0, v = ... }, { t = 0.3, v = ... } ], interp = "smooth" }` | Multi-key curve; `interp` is `linear`, `smooth` or `step` |

Over-lifetime curves: `size` (`[w, h]`, or a number `v` for `[v, v]`, as the constant, a ramp's ends or a key's `v`), `color` (RGBA), `alpha` (multiplies colour alpha), `speed_curve` (multiplies velocity). Per-particle random ranges: `size_scale`, `brightness`, `rotation` (degrees), `angular_velocity` (degrees per second). Legacy inline keys (`lifetime_min`/`max`, `speed_min`/`max`, scalar `size_start`/`size_end`, `color_start`/`color_end`, `burst_count`) still work and fold into these.

## Emission Shapes

| Shape | Asset form | Inline form |
|---|---|---|
| `point` | `shape = { kind = "point" }` | `shape = "point"` |
| `sphere` | `{ kind = "sphere", radius = 0.5 }` | `shape = "sphere"`, `shape_radius` |
| `cone` | `{ kind = "cone", radius = 0.15, angle = 10 }` — spawns on a disc of `radius` perpendicular to `direction`, moving within `angle` degrees | `shape = "cone"`, `shape_angle`, `shape_radius` (cones spawn from a point unless set) |
| `box` | `{ kind = "box", extents = [x, y, z] }` | `shape = "box"`, `shape_extents` |

`shape_offset` translates the spawn region relative to the emitter. `shape_axis_u` / `shape_axis_v` orient a box ([ADR 0061](https://github.com/chrischaps/Flint/blob/main/docs/adr/0061-flight-trails-from-script-driven-emitters.md)): `extents.x` runs along `u`, `extents.y` along `v`, `extents.z` along their cross product; zero or parallel axes fall back to axis-aligned.

`local_axes` decides whether `direction`, `shape_offset`, the shape axes and the [forces](#motion-and-forces) rotate with the entity's world rotation (and scale with its scale). Assets default to `true`; inline components default to `false` so existing scripts that drive `shape_axis_u` in world space (the prologue flight trails) keep working.

## Motion and Forces

Every particle feels `gravity` and exponential `damping` (frame-rate independent). `inherit_velocity` adds a fraction of the emitter's own velocity at birth; `emission_per_meter` spawns particles along the emitter's path as it moves (trails), and rate emission interpolates spawn positions across the frame so a fast emitter leaves a continuous stream rather than clumps.

Asset emitters can add `[[emitters.forces]]`:

| `kind` | Fields | Effect | Axes |
|---|---|---|---|
| `wind` | `velocity`, `strength` | Pulls velocity toward `velocity` at `strength` per second | `velocity`: the emitter's (it turns, never scales) |
| `drag` | `coefficient` | Quadratic drag | none |
| `noise` | `strength`, `frequency`, `speed`, `octaves` | Deterministic turbulence field | sampled at each particle's position, in the space its particles simulate in |
| `vortex` | `center`, `axis`, `strength`, `falloff` | Swirl around an axis through `center` | `center`: a point relative to the emitter, in its axes and scaled with it, like `shape_offset`; `axis`: the emitter's |
| `attractor` | `position`, `strength`, `radius` | Accelerate toward (or, with negative strength, away from) a point | `position`: a point relative to the emitter, like `shape_offset`; `radius` scales with it |

"The emitter's axes" are the ones `direction` and `shape_offset` use. Under `local_axes` they are the entity's, so a force turns with its emitter: give side-by-side emitters (`shape_offset = [-3, 0, 0]`, `[3, 0, 0]`) a vortex each at the same offset, and the swirls stay on their fountains however the entity faces. Without `local_axes` they are the world's. Distances (`center`, `position`, `radius`) scale with the effect's `scale` either way, and with the entity's scale under `local_axes`, as the shape does; `strength`, `falloff` and the wind's speed are as written. `gravity` is the world's and never turns. A `world_space = false` emitter's particles ride the entity, turned with it under `local_axes`, so its forces turn along with them.

## Bursts

`[[emitters.bursts]]` entries fire `count` particles (scalar or `[min, max]`) at `time` seconds into the emitter's timeline, then every `interval` for `cycles` repeats (`0` = forever, with `probability` per firing). The timeline restarts when a looping `duration` wraps, so a burst at `time = 0` with `duration = 1.5` is a metronome. `start_delay` holds emission after play begins. The legacy inline `burst_count` is a single burst at `t = 0`.

## Prewarm

An effect starts empty, so one whose particles live for seconds needs those seconds to fill: a flock of motes that live 14 s takes 14 s to gather. `prewarm` places it already that old. `prewarm = 14` on an emitter, on an effect file's top level, or on the `particle_effect` component simulates those seconds before the effect's first frame, so a scene opens on the steady state and `play_effect` of a looping ambience is already there rather than popping in. `prewarm = true` is the longest lifetime (the emitter's own, or the effect's longest), `false` or `0` none.

```toml
name = "fireflies"
prewarm = true            # every emitter naming none of its own

[[emitters]]
name = "motes"
lifetime = [12.0, 16.0]
emission_rate = 250.0

[[emitters]]
name = "intro_flash"      # a one-shot: fires on the first frame, not during the prewarm
prewarm = 0
burst_count = 40
looping = false
duration = 0.1
```

Each emitter starts its own seconds before the end, so a one-shot beside a warmed ambience still fires when the effect appears; a sub-emitter's target runs at least as long as the emitter feeding it. The component's `prewarm` stands in for the effect file's (`play_effect(name, x, y, z, prewarm)` likewise), and an emitter that names its own keeps it.

The seconds run at the fixed 1/60 s step through the same step as play, with the per-effect `budget`, the global cap and sub-emitters all binding as they do in play, so a prewarmed effect's first frame is, bit for bit, the frame that many seconds of fixed-step play draw with the same seed, and its noise goes on from there. It is computed when the effect is placed (the scene load, `play_effect`, a restart), so a long prewarm of a dense effect is a load-time cost: 14 s is 840 steps, and Murmuration's flock (3,787 motes by then) took about a second of a debug build's load. An effect that is placed stopped (`autoplay = false`) has nothing to warm, and starting it later doesn't. A prewarm is at most 120 s.

### Warming a moving emitter

An effect's `prewarm` warms the emitter where it stands. An emitter a script flies can't be warmed that way, because its shape is the path it flew: a flock carrying an attractor gathers into a knot round its first position, and a trail emitted by the metre (`emission_per_meter`) draws nothing standing still. Warm the scene instead. `prewarm` under `[scene]` runs the whole game for that many seconds before the first frame: the scripts fly their emitters, physics steps, the particles follow, and the scene opens as if it had been playing all along.

```toml
[scene]
name = "Murmuration"
prewarm = 14              # the director has flown the flock for 14 s by frame 1
```

`flint play --prewarm 14` does the same for one run (`?prewarm=14` on the web page), over the scene's key, and `--prewarm 0` turns a scene's off. The frames run at the run's step (`--frame-step`, else 1/60 s) through the player's own frame, so a take whose scene prewarms 14 s draws on its first frame exactly what the same take draws 14 s in, frame for frame after it: Murmuration's prewarmed take is byte-identical to frames 421 to 451 of a cold one at 30 fps. Nothing is drawn and nothing is heard while it runs (sounds a script plays are dropped, sources start with the first frame), and no scene transition moves on until it ends. Scripts see the time: `total_time()` reads 14 on the first frame. The run's own clocks don't: `--exit-after`, `--screenshot-at`, `--screenshot-every`, an input script's times and `flint capture`'s takes count from the first frame drawn, so a shot list needs no change to start mid-scene. The cost is load time, the whole game's frames rather than one effect's: Murmuration's 14 s are 420 frames of 1/30 s, about 1.8 s of a debug build's load. A scene prewarm is at most 120 s, like an effect's. The effects' own prewarm runs first, when each is placed, and the scene's seconds go on from there. `flint render` doesn't warm a scene: its clock starts at the scene's start, and it says so, so `flint render --script-time 14` draws the moment a 14 s prewarm opens on.

## Sub-emitters

A particle can feed another emitter of its own effect at three moments: when it is born, while it lives, and when it dies. Each is a request to spawn into the emitter it names, made at the particle's position.

```mermaid
flowchart TB
    p["a particle of one emitter"]
    p -- "on_birth<br/>count, as it spawns" --> req
    p -- "on_life<br/>rate a second, per_meter a metre" --> req
    p -- "on_death<br/>count, where it dies" --> req
    req["spawn requests<br/>gathered through the step"]
    req --> cap{"room in the effect's budget<br/>and the global cap?"}
    cap -- "yes" --> spawn["spawned in the target emitter<br/>at the end of the same step"]
    cap -- "no" --> drop["not spawned"]
    spawn -- "its own on_birth requests" --> wait["held for the next step"]
    class p,req,cap,spawn,drop,wait pkg
```

A request made during a step is carried out at the end of that step. A particle spawned that way may ask for more (its own `on_birth`), and those wait for the next step: one hop a step, so a chain of sub-emitters can't run away inside one frame.

`on_death = { emitter = "puff", count = 1, inherit_velocity = 0.2 }` spawns into a sibling emitter where each particle dies; `on_birth` does the same at spawn. Targets are resolved by name inside the effect, self-targeting is rejected, and chains are bounded to one hop per frame with the global budget applied, so an effect cannot run away.

`on_life = { emitter = "trail", rate = 0, per_meter = 6, inherit_velocity = 0 }` spawns into a sibling emitter all the while a particle lives: `rate` a second and `per_meter` a metre it travels (either or both; one of them must be above 0). Each spawn lands where along the particle's path through the step it fell due, so a fast rocket's trail is evenly spaced at any frame rate, and each particle starts part-way to its first spawn so a burst's trails don't drop motes in step. It runs under the same one-hop bound and budgets as `on_death`: a thousand trailing particles fill the budget and no more.

```toml
[[emitters]]
name = "rocket"
emission_rate = 0.0
lifetime = 1.2
speed = 12.0
spread = 0.0
gravity = [0, -6, 0]
on_life = { emitter = "trail", per_meter = 6 }
on_death = { emitter = "bloom", count = 40 }
bursts = [{ time = 0.0, count = 1 }]

[[emitters]]
name = "trail"           # emits nothing itself; the rocket feeds it
emission_rate = 0.0
lifetime = [0.4, 0.8]
speed = [0.0, 0.3]
```

## Variations: `extends`

An emitter can start from another emitter of the same effect and write only what it changes. Three columns that read one colour ramp three ways are one emitter and two short ones:

```toml
[[emitters]]
name = "linear"
emission_rate = 70.0
lifetime = 4.0
shape = { kind = "sphere", radius = 0.06 }
shape_offset = [-1.3, 0.0, 0.0]
color = { keys = [ { t = 0.0, v = [1.0, 0.82, 0.35, 1.0] }, { t = 1.0, v = [0.30, 0.78, 1.0, 1.0] } ], interp = "linear" }

[[emitters]]
name = "step"
extends = "linear"
shape_offset = [1.3, 0.0, 0.0]
color = { interp = "step" }      # linear's keys, held instead of blended
```

The emitter's table starts as its base's, and each key it writes goes over it:

- **A table merges key by key**, at every depth: `color = { interp = "step" }` keeps the base's keys, `shape = { radius = 0.2 }` keeps its `kind`, `on_death = { count = 4 }` keeps its target. A table of another form replaces instead: a different `kind` (a cone over a sphere), or a curve written as `keys` over one written as `start`/`end`.
- **Everything else replaces**: numbers, strings and every array. `forces`, `bursts` and a curve's `keys` are never merged, so to change one force, write the whole list.

A base can itself extend another and can come anywhere in the file; its `name` is never inherited. An emitter can't take away a key its base writes, only write another value. An `extends` that names no emitter in the effect, or a chain that comes back to itself, is a load error naming both: `fx.particles.toml: emitter "step" extends "liner", which is not an emitter in this effect (did you mean `linear`?)`, `emitter "a" extends "b", which extends "a": a cycle`. A mistake in a key the base writes is said once, at the base. `extends` names an emitter of its own file; an inline `particle_emitter` has nothing to extend, so writing it is a problem `flint check` reports.

In the effect editor (`flint edit fx.particles.toml`) an emitter that extends shows `← base` in the list, and its section names its own keys: the rest are the base's and follow an edit of the base. Saving writes an extending emitter as what differs from its base, so `extends` and the short table survive the round trip.

## Rendering

| Field | Notes |
|---|---|
| `blend_mode` | `alpha`, `additive`, `premultiplied`, `multiply`; what each expects of its image is the table below |
| `sort` | `none`, `back_to_front` (correct alpha), `youngest_first`, `oldest_first` — per emitter, using the camera position |
| `texture` | Sprite image, by file name: `particles/<name>`, then `<name>` beside the scene, the same beside each directory above it up to the project root, then the engine's ([where the engine looks](assets.md#where-the-engine-looks-for-a-file)). Empty draws a procedural soft disc |
| `frames_x`, `frames_y`, `animate_frames`, `frame_rate`, `random_start_frame` | Sprite sheets: frames follow lifetime, or run at `frame_rate` fps, optionally from a random start frame |
| `stretch` | Velocity-aligned billboard stretch in seconds (rain streaks ~0.03) |
| `soft_distance`, `fade_near`, `fade_far`, `lighting`, `fog` | Parsed and saved now; the soft-particle / fade pass is scheduled with the depth-grab work |

Each blend mode multiplies the image by the particle's colour (its `color` and `alpha` over life) and lays the result over what's behind it. The colour is always straight: an alpha of 0.5 means half there, in every mode.

| `blend_mode` | Image | Untextured | What's behind becomes |
|---|---|---|---|
| `alpha` | Straight: rgb is the colour, alpha the coverage | The soft disc | `behind * (1 - a) + rgb * a` |
| `additive` | Straight | The soft disc | `behind + rgb * a` |
| `premultiplied` | Premultiplied: rgb already times its own alpha, so a texel with colour and no alpha adds light (a flame's glow beside its smoke) | The soft disc, premultiplied, which draws as `alpha` does | `rgb + behind * (1 - a)`, the colour premultiplied by its alpha first |
| `multiply` | Straight | The soft disc | `behind * (1 - a + rgb * a)`: toward `behind * rgb` by alpha, never brighter (rgb above 1 counts as 1) |

A straight image under `premultiplied` adds light wherever its alpha is below its colour (a white-cornered sprite draws as a square), so premultiply it, or use `alpha`.

Particles are unlit and draw after transparents, before the wireframe overlay. Emitters whose blend mode is order-dependent are drawn far-to-near by emitter distance; additive emitters last.

## Budget and Performance

The system keeps a global alive cap (default 100 000; the F3 Particles panel exposes it) and an optional per-effect `budget`. Each emitter's `max_particles` is capped at 10 000. Instance data is uploaded with one `write_buffer` per frame into a buffer that grows on demand, and component TOML is re-parsed only when it changes.

## Component Schema

### `particle_effect`

| Field | Type | Default | Description |
|---|---|---|---|
| `effect` | string | "" | Effect name (`name` field or file stem of a `particles/*.particles.toml`). Every effect file the scene can see is loaded, a nearer one hiding a farther one of the same name; a name that matches none is a warning listing each path tried. `flint asset where particles <name> --scene <scene>` shows the search |
| `playing` / `autoplay` | bool | false / true | Playback state; `start_emitter` / `stop_emitter` toggle `playing` |
| `scale` | f32 | 1.0 | Multiplies size, speed and shape distances |
| `emission_scale` | f32 | 1.0 | Multiplies every emitter's rate |
| `seed` | i32 | 0 | RNG seed override (0 = derive from the effect seed and this entity) |
| `prewarm` | any | unset | In place of the effect's own [prewarm](#prewarm): seconds already run when placed, or `true` for the effect's longest lifetime |

### `particle_emitter`

| Field | Type | Default | Description |
|---|---|---|---|
| `name` | string | unset | The emitter's name |
| `extends` | string | unset | In an effect file, the emitter this one starts from ([Variations](#variations-extends)); an inline emitter has none |
| `lifetime`, `speed` | any | unset | A number or `[min, max]` ([Ranges and Curves](#ranges-and-curves)); each wins over its legacy `_min` / `_max` pair |
| `size`, `color`, `alpha`, `speed_curve` | any | unset | Curves over life; `size` and `color` win over `size_start` / `size_end` and `color_start` / `color_end` |
| `size_scale`, `brightness` | any | 1 | Per-particle multipliers: a number or `[min, max]` |
| `rotation`, `angular_velocity` | any | [0, 360] / 0 | Initial rotation and spin, degrees (per second): a number or `[min, max]` |
| `bursts`, `forces` | array of tables | unset | [Bursts](#bursts) and [forces](#motion-and-forces), as in an effect asset |
| `on_death`, `on_birth`, `on_life` | table | unset | [Sub-emitters](#sub-emitters); `trail` is reserved |
| `lighting` / `fog` | f32 / bool | 0 / false | Scene lighting and fog on the particles |
| `emission_rate` | f32 | 10.0 | Particles per second (0 = burst-only) |
| `emission_per_meter` | f32 | 0.0 | Particles per metre of emitter travel |
| `burst_count` | i32 | 0 | Particles fired on play/loop start |
| `max_particles` | i32 | 256 | Pool capacity (max 10,000) |
| `lifetime_min` / `lifetime_max` | f32 | 1.0 / 2.0 | Particle lifetime range in seconds |
| `speed_min` / `speed_max` | f32 | 1.0 / 3.0 | Initial speed range |
| `direction` | vec3 | [0,1,0] | Base emission direction |
| `spread` | f32 | 15.0 | Random deviation angle in degrees |
| `gravity` | vec3 | [0,-9.81,0] | Acceleration |
| `damping` | f32 | 0.0 | Exponential velocity decay per second |
| `inherit_velocity` | f32 | 0.0 | Fraction of emitter velocity added at birth |
| `size_start` / `size_end` | f32 | 0.1 / 0.0 | Size at birth / death |
| `color_start` / `color_end` | vec4 | [1,1,1,1] / [1,1,1,0] | RGBA at birth / death |
| `rotation_min` / `rotation_max` | f32 | unset | Initial rotation range, degrees; written, they replace `rotation` (an unwritten one of the pair is 0 / 360) |
| `angular_velocity_min` / `angular_velocity_max` | f32 | unset | Spin range, degrees per second; written, they replace `angular_velocity` (an unwritten one is 0) |
| `texture` | string | "" | Sprite texture (empty = soft disc) |
| `stretch` | f32 | 0.0 | Velocity-aligned billboard stretch, seconds |
| `frames_x` / `frames_y` | i32 | 1 / 1 | Sprite sheet columns / rows |
| `animate_frames` | bool | false | Advance frames over lifetime |
| `frame_rate` | f32 | 0.0 | Frames per second (0 = follow `animate_frames`) |
| `random_start_frame` | bool | false | Random starting frame per particle |
| `blend_mode` | string | "alpha" | `alpha`, `additive`, `premultiplied`, `multiply` |
| `sort` | string | "none" | `none`, `back_to_front`, `youngest_first`, `oldest_first` |
| `shape` | any | "point" | `point`, `sphere`, `cone`, `box`, or a [shape table](#emission-shapes) `{ kind = "cone", .. }` |
| `shape_radius` | f32 | unset | Sphere radius (0.5 unset); cone spawn-disc radius (a point unset) |
| `shape_angle` | f32 | 30.0 | Cone half-angle, degrees |
| `shape_extents` | vec3 | [0.5,0.5,0.5] | Box half-extents |
| `shape_offset` | vec3 | [0,0,0] | Spawn-region translation relative to the emitter |
| `shape_axis_u` / `shape_axis_v` | vec3 | [0,0,0] | Box orientation (zero = axis-aligned) |
| `local_axes` | bool | false | Rotate direction, shape axes and forces with the entity |
| `world_space` | bool | true | `true`: particles stay where born. `false`: they ride with the emitter |
| `duration` | f32 | 0.0 | Emitter duration (0 = infinite) |
| `looping` | bool | true | Loop when duration expires |
| `start_delay` | f32 | 0.0 | Seconds before emission begins |
| `prewarm` | any | unset | Seconds the emitter has already run when the scene opens, or `true` for its longest lifetime ([Prewarm](#prewarm)) |
| `playing` / `autoplay` | bool | false / true | Playback state |
| `soft_distance`, `fade_near`, `fade_far` | f32 | 0 | Reserved for the soft-particle pass |

### Live Fields

The particle system fingerprints each component and re-resolves it only when the TOML actually changes, so a script can retune a running emitter with `set_field` on any field. Changes to `max_particles` rebuild the pool; everything else applies without restarting. Changing `playing` or `autoplay` starts (resetting the emitter clock and burst timeline) or stops the emitter.

## Scripting Integration

| Function | Description |
|----------|-------------|
| `emit_burst(entity_id, count)` | Fire N particles now on every emitter of the entity's effect |
| `start_emitter(entity_id)` / `stop_emitter(entity_id)` | Set `playing` on the component (works for both component kinds) |
| `set_emission_rate(entity_id, rate)` | Change an inline emitter's rate |
| `play_effect(name, x, y, z)` | Spawn a detached one-shot instance of a registered effect; returns a handle |
| `play_effect(name, x, y, z, prewarm)` | The same, already `prewarm` seconds old (0 for none), in place of the effect's own [prewarm](#prewarm) |
| `stop_effect(handle)` | Stop emission; particles in flight finish and the instance is removed when empty |
| `set_effect_param(handle, param, value)` | `emission_scale`, `scale`, `playing` (> 0.5), or `x` / `y` / `z` to move it |
| `particle_count(entity_id)` | Particles alive across all emitters of the entity's emitter or effect; 0 for none |
| `effect_count(handle)` | Particles alive across all emitters of a detached effect; 0 once it's gone |
| `effect_alive(handle)` | `true` from its `play_effect` while it emits or has particles in flight; `false` once it's stopped and empty (and removed), or when its effect was never found |

The counts are the ones the F3 Particles panel shows, read from the same instances. A count read in `on_update` is the world after the last step, so a burst queued this frame shows up next frame. A handle played earlier in the same frame is already alive. A readout can then say what's really there, and a script can drop a handle once it's spent rather than guess how long it lasts:

```rust
// Rhai: how many lanterns still burn, and how many embers fly
let lanterns = [];
fn on_update() {
    lanterns.retain(|h| effect_alive(h));
    let embers = 0;
    for h in lanterns { embers += effect_count(h); }
    let flock = particle_count(get_entity("flock"));
    draw_text(20.0, 20.0, `${flock} motes in the flock`, 16.0, 1.0, 1.0, 1.0, 1.0);
    draw_text(20.0, 44.0, `${lanterns.len()} lanterns burning ${embers} embers`, 16.0, 1.0, 1.0, 1.0, 1.0);
}
```

```rust
// Rhai: sparks where the hammer lands, a puff of dust that follows the cart
fn on_collision() {
    let me = self_entity();
    let p = get_position(me);
    play_effect("impact_sparks", p.x, p.y, p.z);
}

fn on_init() {
    let p = get_position(self_entity());
    let dust = play_effect("cart_dust", p.x, p.y, p.z);
    set_field(self_entity(), "cart_state", "dust", dust);
}

fn on_update() {
    let dust = get_field(self_entity(), "cart_state", "dust");
    let p = get_position(self_entity());
    set_effect_param(dust, "x", p.x);
    set_effect_param(dust, "z", p.z);
}
```

## Headless Verification

`flint render scene.scene.toml --particle-time 2.0` steps every emitter and effect for two seconds at 1/60 s before capturing, so the frame shows an established effect rather than an empty emitter. Without the flag no particles are simulated and existing snapshots are unchanged, except that a [prewarmed](#prewarm) effect is warm at load, so `--particle-time 0` shows it in its steady state. The editor's `flint edit fx.particles.toml --render out.png --anim-time 1.5` does the same for one asset in isolation.

## Architecture

- **`effect.rs`** — the authored `ParticleEffect` / `EmitterDef` (serde), lenient scalar-or-range spellings, `resolve()` into the runtime `EmitterConfig`
- **`sim.rs`** — spawning, forces, curves, bursts, sub-emitter requests; operates on one emitter and a read-only frame, which is the seam a future GPU compute path would replace
- **`sync.rs`** — `EffectInstance` per entity (or detached handle), world sync with fingerprints, deterministic packing and per-emitter sorting
- **`ParticleSystem`** — the `RuntimeSystem`; `step`, `simulate_to`, `pack`
- **`render/`** (`ParticlesFeature`) — the package's own render feature, which every host's renderer is given: the single upload used by the player, viewer, editor and `flint render`; four blend pipelines over one shared instance buffer. `flint-render` has no particle code

Deferred by [ADR 0068](https://github.com/chrischaps/Flint/blob/main/docs/adr/0068-particle-effect-assets-and-deterministic-sim.md): GPU compute simulation, ribbons/trails (the `trail` key is reserved), mesh particles, soft particles and distance fade, collision.

## Recipes

The four editor presets are the maintained recipes: `flint edit new.particles.toml --preset fire|smoke|sparks|rain` writes one to disk and opens it. The inline equivalents below still work.

### Fire
```toml
emission_rate = 40.0
gravity = [0, 2.0, 0]
color_start = [1.0, 0.7, 0.1, 0.9]
color_end = [1.0, 0.1, 0.0, 0.0]
blend_mode = "additive"
shape = "sphere"
shape_radius = 0.15
```

### Smoke
```toml
emission_rate = 8.0
gravity = [0, 0.5, 0]
damping = 0.3
size_start = 0.1
size_end = 0.6
color_start = [0.4, 0.4, 0.4, 0.3]
color_end = [0.6, 0.6, 0.6, 0.0]
blend_mode = "alpha"
sort = "back_to_front"
```

### Rain

Rain is the case `stretch` exists for. A camera-facing quad makes rain look like falling confetti; a velocity-aligned one makes it look like rain.

```toml
emission_rate = 4000.0
lifetime_min = 1.2
lifetime_max = 1.2
gravity = [0.6, -14.0, 0.0]      # tilt X/Z to slant with the wind
speed_min = 0.0
speed_max = 0.5
size_start = 0.012
size_end = 0.012
color_start = [0.72, 0.78, 0.86, 0.5]
color_end = [0.72, 0.78, 0.86, 0.0]
stretch = 0.03                   # elongate along on-screen motion
shape = "box"
shape_extents = [14.0, 0.5, 14.0]
```

Keep `stretch` small — 0.03 already reads as heavy rain. Attach the emitter to something that follows the camera; budget with `emission_rate × lifetime`; slant by tilting `gravity`; dim the colours to the scene's light, since particles are unlit.

## Further Reading

- [Particle Editor](../guides/particle-editor.md) --- authoring effects interactively
- [Scripting](scripting.md) --- full scripting API including particle functions
- [Debug Panels](../guides/debug-panels.md) --- the F3 Particles panel
- [Rendering](rendering.md) --- the GPU pipeline that draws particles
- [Physics and Runtime](physics-and-runtime.md) --- the game loop that drives particle simulation
