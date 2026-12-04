# Debug Panels

> **Package:** `debug-hud`, a standard package: a game has the F3 panels, F2's graph and the corner cards unless its `[packages]` sets `debug-hud = false`. F4's Rendering & Effects panel is the kernel's. The Particles panel is the `particles` package's, the Physics panel the `physics` package's and the Audio panel the `audio` package's. The Living Props panel and the F5-F8 keys are the `living` package's, and the Music Guide, the Manifest Map and their keys are the `rhythm` package's; each draws in the HUD only when debug-hud is in ([Packages](../concepts/packages.md)).

The debug panels let you change a running game's values while you watch (the sea, the grass, the post effects, a script's controller) and write what you settle on back into the scene file. Open them when a look or a feel has to be tuned by eye, or when you want to see what a system is doing.

Flint's runtime tuning surface is a set of egui **debug panels** that live in the `debug-hud` package's crate, `flint-debug-ui`, and are hosted by the player. One of them, F4's Rendering & Effects panel, is the kernel's (`flint-widgets`, with the widgets every panel draws with), so the scene viewer hosts it too without the package (#1583). They exist so that a tuning session ends as a diff to the scene file rather than as notes: every panel edits live values, and most can write those values back into the scene TOML.

Panels are dev surface. They compile only when the player's `debug-hud` cargo feature is on (it is on by default), and a feature-off build carries zero panel code and must still compile.

## Keys

The debug keys are a table (#717): each belongs to an owner (the player, or a scene subsystem), has an action name an input config's [`[debug_keys]`](../concepts/physics-and-runtime.md#debug-keys) can move, unbind or turn off, and acts only where its owner is. **F1** shows the table over the running game; `flint play <scene> --list-keys [--json]` prints it.

![The F1 card in the Living Props bench, with an input config that moves stats to F10, unbinds the freeze and binds backquote to the game's console](../images/debug-keys-f1.png)

| Key | Action | What it does | Owner, and where it acts |
|-----|--------|--------------|--------------------------|
| `F1` | `keys` | This table, over the game | player, always |
| `F2` | `stats` | The **stats overlay**: the [frame-time graph](profiling.md#the-frame-time-graph) and its hitch counters over the rendering stats; a second press shows the graph alone in a corner, a third closes it | player, always (and the scene viewer: its F2 has the graph and hitch counters above its rendering stats, with bars split into `update`, `render`, `egui` and `elsewhere`; no compact form) |
| `Shift+F2` | `capture_frame` | Capture the next frame for the frame debugger: a `.flintframe` folder in `captures/` ([Capturing from the running player](profiling.md#capturing-from-the-running-player)); the note at the top names it | player, always (desktop) |
| `Shift+F3` | `save_trace` | Save the last seconds of the engine's scopes as a trace in `traces/` ([Recording a trace](profiling.md#recording-a-trace)); the first press starts the recorder when no flag did | player, always, in a build with the recorder (desktop) |
| `F3` | `panels` | Every scene-component panel the current scene created (ocean, grass, camera, particles, styles, Living Props), a [panel for each component whose schema asks for one](#a-panel-from-a-schema), and every panel a game added | player, always |
| `F4` | `render_panel` | The **Rendering & Effects** panel, on its own so it never flips out of phase with F3 | player, always (and the scene viewer) |
| `F11` | `fullscreen` | Fullscreen, or back to the window | player, always |
| `F5` | `living_freeze` | Freeze or unfreeze a scene's [living props](#living-props-f3), as the panel's **Freeze** | living, in a scene with living props or wooze |
| `F6` | `living_flip` | Living Props [A/B](#comparing-two-presets-ab): show the other preset, starting a comparison if none is running | living, same |
| `F7` | `living_split` | Living Props A/B: split the view, A left and B right, or put it back | living, same |
| `F8` | `living_pick` | Living Props: [pick the tree](#picking-a-tree-in-the-world) at the view centre, as a click would with the cursor free | living, same |
| `Shift+F8` | `living_pick_next` | Pick the next tree by name, for a click that missed | living, same |
| `` ` `` (backquote) | `music_guide` | **Music Guide** | music, while a [music session](../concepts/music-sessions.md) with a chart plays |
| `\` (backslash) | `manifest_map` | **Manifest Map** timeline strip | music, same |
| `F9` | `music_force_fail` | Force the full rewind, seam and reassembly | music, same |

`Escape` is not in the table: it lets go of a picked tree first, otherwise releases the mouse so panels can be clicked (clicking the world recaptures it), and is the game's when it binds it ([Escape](../concepts/physics-and-runtime.md#escape)).

Where its owner isn't, a key is the game's like any other: in a scene with no living props, F5 reaches the game. So does any debug key the game's input config binds, and a press the table does take never reaches the game. Opening any panel releases the cursor; closing the last one recaptures it if the scene has a player entity. When a key has nothing to toggle (no panels in the scene, no renderer, a music session that has ended) the player says so instead: a short note at the top of the window for about two seconds, and the same line in the console (`[debug] F3: no debug panels in this scene`).

The old per-effect function keys (F1 debug-mode cycle, F4 shadows, F5 to F10 per-effect toggles, F12 kuwahara) are gone. Everything they flipped now lives in the Rendering & Effects panel, along with the non-binary parameters those keys could never expose ([ADR 0053](https://github.com/chrischaps/Flint/blob/main/docs/adr/0053-one-rendering-and-effects-menu-on-f4.md), consolidated render debug menu). F5 to F7 came back for Living Props, and F1 for the table of keys.

The editors `flint edit` opens have the same F1 (#1170): the card lists the
host's F1 and the editor's own keys ([the `edit` command](../cli-reference/overview.md#one-host-the-same-flags)).

A package declares its subsystem's keys when it registers (`Registry::debug_keys`, a `DebugKeyGroup` of action, default key and what it does; `flint_package`) and acts on them in `Subsystem::on_debug_key`; the table and F1 pick it up with no other edit.

## Layout

Side panels are fold-open headers distributed across up to three columns. Column assignment is a greedy lightest-bin pass over each panel's `weight()`, about how many rows tall it is, so the tall panels do not all land in one column: Rendering & Effects weighs 60, Ocean Debug 46, Styles 24, Grass Debug 22, Audio 20, Particles 14, Physics 12, Vehicles 4 plus, for every vehicle, 12 and one for each wheel, a schema's panel one for each row it draws, and anything else, Living Props and every panel a game's extension adds included, 6. The assignment is deterministic and never produces an empty column.

A panel can instead ask for the `Bottom` layout, a full-width strip. The Manifest Map uses it; timeline-shaped panels should.

Columns open 300 points wide. Drag a column's left edge to resize it, between 280 points and half the window. The F2 stats overlay sits just left of the columns. It shows the GPU's time per phase too, where the device can time ([Profiling](profiling.md)).

The panels are the top layer of the player's egui pass. Back to front, it draws script UI (`on_draw_ui`), then a game's own egui (`PlayerExtension::ui`), then the debug panels. The panels float on egui's Foreground order instead of being egui `SidePanel`s. A `SidePanel` always paints on the background layer, under any egui window a game opens, so the panels would end up hidden behind the game's UI.

## The Panel Roster

Scene-component panels are created **only when their driving component is present** on some entity, so a scene with no ocean never sees an ocean panel. A scene transition (`load_scene`) drops them and makes the new scene's; Rendering & Effects and a game's own panels stay, open or closed as they were.

The panels come from several places and end up in one list, which two keys open:

```mermaid
flowchart TB
    dh["the debug-hud package<br/>a panel from a schema, Camera, Styles"] --> all
    pk["a package the scene uses<br/>Ocean Debug, Grass Debug, Particles,<br/>Physics, Audio, Vehicles, Living Props"] --> all
    rh["the rhythm package, while a charted session plays<br/>Music Guide, Manifest Map"] --> all
    kn["the kernel<br/>Rendering and Effects, Expression"] --> all
    gm["a game's extension<br/>the panels it names"] --> all
    all["the run's panels<br/>one list, each panel synced once a frame"]
    all --> f3["F3<br/>opens or closes every panel<br/>but Rendering and Effects"]
    all --> f4["F4<br/>opens or closes<br/>Rendering and Effects alone"]
    class dh,pk,rh pkg
    class kn,all kernel
    class gm host
    class f3,f4 you
```

<p class="diagram-key"><span class="pkg">a package</span><span class="kernel">the kernel</span><span class="host">a game's own binary</span><span class="you">a key you press</span></p>

- The **debug-hud package** makes the panels that belong to no other package: one for each component whose schema asks for one, Camera, and Styles. It also lays every panel out and answers F3 and F4.
- **A package with a panel** makes it for a scene that uses the package: ocean, grass, particles, physics, audio, vehicle and living each have one. A game whose `[packages]` leaves the package out gets no panel from it.
- The **rhythm package** adds the Music Guide and the Manifest Map when a charted music session starts and takes them away when it ends. Its own keys open each.
- The **kernel** has two. Rendering & Effects is its panel (the scene viewer shows it too), and the HUD makes it once for the run and keeps it across scenes. Expression is there while the run has an expression feed.
- **A game's extension** names its own ([below](#adding-a-panel-from-a-game)).

All of them need the debug HUD: a player without the debug-hud package has no list, so none is made. F3 flips every panel in the list except Rendering & Effects, which has F4 to itself so the two never get out of phase.

| Panel | Component | What it tunes |
|-------|-----------|---------------|
| Ocean Debug | `ocean` | Wave spectrum, colours, foam, contact foam, cel band edges, clarity and turbidity, grid, CPU/GPU parity probe |
| Camera | `camera_tuning` | Vertical FOV (the same component is applied even without the panel) |
| Grass Debug | `terrain` with `grass.enabled`, or a `grass_ground` | Every field of the [grass](../concepts/terrain.md#grass) block, the [woozy grass](../concepts/procgen.md#woozy-grass) clock and comb included |
| (its schema's title) | any component one of whose fields says `panel = ...` in its schema | Its status line, trigger buttons and tune fields. [Below](#a-panel-from-a-schema) |
| Rendering & Effects | always, when a renderer exists | See below |
| Particles | `particle_emitter` or `particle_effect` | Alive counts per effect instance, play / stop / burst, the global particle budget, and a draw toggle that keeps simulating while hiding the result |
| Physics | `rigidbody` or `collider` | Nothing to tune: the bodies by type, dynamic ones awake and asleep, colliders and sensors, joints, the last step's contact pairs and points, the step's time and the gravity; and the switch for the [physics view](../concepts/physics-and-runtime.md#seeing-the-colliders) (`--debug-mode physics`), with a box each for colliders, joints and contacts and the colours' legend |
| Audio | `audio_source`, `audio_trigger` or `script` | Nothing to tune: the mixer's voices and the most there have been; the buses as a tree, each with the game's volume, the player's, its duck as it dips, its low-pass and its level; every sound playing, with who asked for it, its volume and pitch, how far off it is and what the distance leaves of it; the one-shots let go and the names that are no sound or bus; and the switch for the [audio view](../concepts/audio.md#seeing-the-sound) (`--debug-mode audio`), with a box each for reach, listener and one-shots |
| Vehicles | `vehicle` | Each vehicle's speed, slip and yaw rate against the assist's target, each wheel's contact, compression and slip, and sliders for the `vehicle` component's tuning, written to the component as they move |
| Styles | a `[post_process.styles]` table, or a `style_mask` entity | The [style editor](../concepts/stylize-passes.md) F4 has, plus the scene's styled entities, each with its style and that style's mask-view hue |
| Living Props | `living_prop` | Every knob of a grove live, the warped clock as a curve, freeze and single-step, a pose overlay, picking a tree in the world to tune its species, and presets saved as TOML. [Below](#living-props-f3) |
| Music Guide | active music session | Upcoming input windows and per-channel targets |
| Manifest Map | active music session | Suite structure, playhead, this run's history |
| Expression | an expression feed (`--expression-timeline`, `--expression-listen`) | Nothing to tune: what scripts hear. The latest `expression()` state as a table, its source and how long ago it arrived (game time), the last 12 states newest first with what changed in each, the timeline's playhead and next event, and the socket's connections and dropped lines. [Scripting](../concepts/scripting.md#expression-api) |

Before #744 the engine also shipped five panels for one game's components (Float's day/time, weather, reality tears, visitor and dead calm). They are schema lines in that game now, and any game's controller gets the same with no Rust.

## A Panel From a Schema

A script-driven controller usually wants the same three things on a debug panel: a status line saying what it is doing, a button or two to make it do something now, and a few dials. Say so beside its fields, in the component's schema, and every entity carrying the component gets an F3 panel:

```toml
[component.harbour_lantern.panel]
title = "Lantern"                          # optional; the default is "Harbour lantern"

[component.harbour_lantern.fields]
phase = { type = "f32", default = 0.0, panel = { role = "status", labels = ["Dark", "Kindling", "Lit", "Guttering"] } }
night = { type = "f32", default = 0.0, panel = { role = "status", format = "night {:.0}" } }
trigger_light = { type = "f32", default = -1.0, panel = { role = "trigger", label = "Light now" } }
burn_duration_s = { type = "f32", default = 150.0, min = 1.0, panel = "tune" }
```

A field's `panel` is a role, or a table with a `role` and the keys below. The panel's rows are in the order the fields are written.

| Role | On the panel |
|------|--------------|
| `status` | Read only: a part of the one status line at the top, the parts joined by `·` |
| `trigger` | A button that writes `press` into the component once, for the script to act on and clear: `true` for a `bool` field, `1` for a number. With `labels`, a button per name, each writing its index |
| `tune` | An editor: a checkbox for a `bool`, a choice for an `enum` or for a number with `labels`, a text box for a string, a drag value (or a slider) for a number. A tune field with a `format` is on the status line too |

| Key | For | Means |
|-----|-----|-------|
| `label` | any | What the row is called (default: the field's name, so `burn_duration_s` reads "Burn duration s"). The field's `description` shows on hover |
| `labels` | a number | Names for its values 0, 1, 2...: what the status line says, the choices a tune row offers, a trigger's buttons. An empty name is no button |
| `format` | status | How the value reads: `{}` is the value (its label's name if it has labels), `{:.N}` the number to N places, `{:clock}` hours as `HH:MM` |
| `scale` | status | The status line shows the value times this (`100` for a percentage) |
| `unset` | a number | The value that means "not set" (`-1`: the script decides). The status line leaves it out; a tune row is a checkbox that writes it when cleared |
| `from` | tune with `unset` | The field whose live value the row starts from when checked (the weather's state, for a forced state) |
| `min`, `max` | tune | The editor's range, when it isn't the field's own `min` and `max`. A field with an `unset` outside its range keeps the range here, so validation doesn't refuse the `-1` |
| `step` | tune | A drag value's speed |
| `slider` | tune | A slider instead of a drag value; needs both ends |
| `presets` | tune | Buttons under the editor that jump to a value: `[["Dawn", 6.0], ["Noon", 12.5]]` |
| `commit` | tune | `false` keeps a field the script owns (a day counter) out of Commit to File and Reset |
| `press` | trigger | What the button writes, when not `true` or `1` |

`[component.<name>.panel]` holds only `title`, and is optional: a component is on a panel as soon as one field says so. A mistake (a role that is none, a key a field's panel doesn't hold, a `format` with no placeholder) is a `bad-panel` warning from `flint validate` and `flint check` naming the file and the field; that row is left off, and the rest of the schema loads as it did. An engine from before #744 ignores a field's `panel` key, so a game can write its panel lines before it updates its engine (the `[component.<name>.panel]` table it would refuse).

`flint schema <component>` shows what the panel holds without opening F3: a `Panel "<title>":` line under the header naming each role's fields, and `--format json` the whole of it as `panel` ([Schemas as data](../concepts/schemas.md#schemas-as-data)).

The panel is a live view of the component. Each frame it writes what you changed and reads the component back, so a field the script moves (the time of day while it advances) is what the slider shows, and a trigger is one write that the script clears. Reset puts back the tune fields the scene loaded with, and Commit to File writes them into the scene file. When several entities carry the component, each gets a panel, titled with its name.

### Rendering & Effects (F4)

One consolidated home for every render and post-effect control. Its groups, top to bottom:

- **Post chain**: "Freeze script post overrides" (player only; see below), post-processing on/off, exposure, vignette on/off, vignette intensity and smoothness, chromatic aberration, radial blur, desaturate.
- **SSAO**: enabled, radius, intensity, bias, samples (1 to 64; 16 is the quality/cost sweet spot).
- **Depth of field**: strength, focus distance, focus range.
- **Fog**: enabled, colour, density, start, end, height fog on/off, height falloff, height origin.
- **Bloom**: enabled, intensity, threshold, soft threshold.
- **Grade / Grain / FXAA**: lift, gamma, gain, a "Neutral grade" reset, film grain, FXAA.
- **Styles**: a section per registered style (Kuwahara, watercolor, ASCII, pencil, invert, mask view, and any added later), drawn from its declaration, with Defaults, Authored, Copy TOML and Commit to scene buttons. See [Stylize Passes](../concepts/stylize-passes.md).
- **Contour**: enabled, width, threshold, strength, luma, ink colour, fade, boil.
- **Shading boil**: Kuwahara's paint boil, hold each drawing on ones, twos or threes, and what the scene's wooze field says now. See [Shading boil](../concepts/post-processing.md#shading-boil).
- **Render mode**: mode combo (none, matrix, blood, drunk, tron, underwater), mix, the four mode params.
- **Dither / Volumetric**: dither on/off and intensity, volumetric on/off, samples, density, decay.
- **Shadows**: enabled, resolution combo (512, 1024, 2048, 4096). Changing resolution rebuilds the shadow pass.
- **Lighting**: ambient sky, ambient ground, diffuse wrap, Oren-Nayar, sheen colour and strength, "Reset lighting". These are the [lighting levers](../concepts/lighting.md).
- **Camera**: vertical FOV.
- **Debug mode**: the shading combo (PBR, wireframe overlay, wireframe only, normals, depth, UV checker, unlit, metallic/roughness).

Every field maps onto a `[post_process]`, `[environment]` or `[camera]` key documented in [Post-Processing](../concepts/post-processing.md) and [File Formats](../formats/overview.md), or onto a `flint render` flag, so a value found in the panel can be authored.

In the scene viewer the same panel gains two extras: a switch between the scene's authored `[post_process]` block and the viewer's own defaults, and **DoF follow**, which keeps the focus plane on the last selected entity.

### Living Props (F3)

Finding the sweet spot between boil and morph means turning knobs while watching. This panel has them all, on a running grove, and keeps a good setting as a file.

![The panel beside a frozen grove, with the pose overlay on: each prop's lineage and the two poses it's between, over its crown](../images/living-panel.png)

At the top is the warped clock, drawn as what it is: one step's worth of hold, then the ease to the next pose, with the prop riding it as a dot and each branch level a little ahead under `per_level` stagger. It follows one prop: the tree you [picked](#picking-a-tree-in-the-world), or one picked in **Props**, which lists all of them with their lineage seed, pose and ring.

| Section | Knobs |
|---------|-------|
| Clock | `step`, `glide`, `drift` (the field's `amplitude`), `jitter`, `jitter rate` (how fast the boil ticks, times each spec's `jitter.step`; [Leaf jitter](../concepts/procgen.md#leaf-jitter)), `row rate` (how fast a form's words drift along their lines, times each spec's `row_pace`; [Drifting rows](../concepts/procgen.md#drifting-rows)), `stagger` |
| Shading boil | On or off, `paint`, `ink`, and on ones, twos or threes. Paint needs Kuwahara on and ink needs contour on, both in F4, and the panel says so |
| Echoes | `count`, `spread` and `alpha`, with `count = 0` in reach to compare the grove without them |
| Variance | `amount`, `steady` and `keep size`. **Unheld** sets 1, 0 and off: each pose exactly as it grew |
| Silhouette | `softness`: the body's outline feathers at rest, 0 a hard edge; the cards keep theirs ([Softness](../concepts/procgen.md#softness)) |

Hover a knob for a line on what it does; a `mixed` one says why it's mixed instead.

**What a knob does right away.** Nothing here pops except stagger, which can't change without moving a part to its new place on the clock.

- `step` bends the clock from where it stands. `glide` and `drift` reach each part on its next beat, as they do when a script moves them.
- `alpha` applies on the next frame.
- `count` and `spread` can need poses a ring hasn't got: a wider spread wants steps it has already left behind. The ring grows first, and the props keep their old echoes until the new ones have every pose they'd read, which the status line shows as `waiting on poses`. No frame goes without one.
- `amount`, `steady` and `keep size` re-hold what the rings have, from each pose as it grew, so nothing regrows and cached poses change too. The poses in use go first across the whole grove, so a change is on screen long before the last ring is done. With `keep size` off that's a frame. With it on a re-hold costs about what growing a pose does, so the budget sets the pace: the grove of 40 oaks takes about 0.9 s at 60 fps and 4 ms a frame. At a lower frame rate there's less budget a second and the same poses to make, so it can take as long as the rings do to turn over, about 4 s at a 0.5 s step.

**In a grove of several species.** Each species' spec sets its own echoes, stagger and variance, so props can disagree on those knobs. Woozy Grove's four species do on all of them. Where they disagree, the knob reads `mixed` (the slider sits at the first prop's value, the checkbox shows a dash) until you move it.

- Moving a knob sets that one knob on every prop and nothing else. Moving echo `count` gives every prop that count and leaves `spread`, `alpha`, stagger and variance as each species had them. Moving `glide` doesn't touch any of them.
- At **Global** the knobs are the global layer. A species with its own value for a knob, from [`[living.species.<spec>]`](../concepts/procgen.md#species-values), a script or the panel at that species, keeps it whatever the panel does. The knob leaves that species out of what it shows, so it doesn't read `mixed` on its account, and says `1 own` (or `2 own`, and so on) beside it; hover to see which.
- A `mixed` knob counts as moved as soon as you touch it, even if you pick the number it was showing: every prop then has that value, and the knob stops reading `mixed`.
- Variance is held per lineage, so `amount` changes every lineage's amount and each keeps its own `steady` and `keep size`.
- **As loaded** gives back each species' own values, prop by prop and lineage by lineage, and every `[living.species]` value as the scene set it. One a script set or cleared since goes back too.
- **Save** writes only the knobs every prop agrees on and names the ones it left out, so loading the file leaves each species its own of the rest. A preset file or a script that sets a knob still sets it on every prop.
- The clock's four knobs come from the scene's `[wooze]` field, which is one for the whole grove. A scene with no `[wooze]` table runs each species on its spec's clock, and the panel shows those as `mixed` too. Turning any of them gives the scene a field starting from the first prop's clock, which evens out `step` and `glide` across the grove, and the panel says so under the clock. **As loaded** takes the field away again and gives each species its spec's clock back.

![The panel at grove_thorn: the thorns' echo count is their own, marked species with a clear beside it, the clock knobs read global and three zones, the boil and shadows are greyed out, and the pose overlay labels only thorns](../images/living-panel-species.png)

**Tuning one species.** Under the clock, **Tuning** picks whose values the knobs turn: **Global**, or one species, each with its count of trees (`grove_thorn 11`). A dot after a name means that species has values of its own. With a species picked:

- The knobs show what its trees run on, and moving one makes it the species' own, the same as `[living.species.<spec>]` would: it beats the grove's value, the field and its zones, and the other species hold. In Woozy Grove, moving echo `count` at `grove_thorn` changes the 11 thorns and nothing else.
- Each knob says where its value comes from, with the label `flint render --report json` gives the layer: `spec`, `entity`, `global`, `zone:<name>` or `species`. A species whose trees stand in different places can read more than one, such as `global · zone:hush`, or `global · 3 zones` once there are several zones, and the knob then reads `mixed` at the first tree's value. Hover a mark for what each layer is.
- A `species` mark has a **×** beside it, which clears that value so its trees take the layers below again. **Clear all** clears every one. Nothing pops when a value clears, apart from stagger, for the same reasons as above: a clock knob reaches each part on its next beat, and the beat count itself carries on.
- The shading boil and the shadows are greyed out under **Whole scene only**, with the reason: the boil is one screen pass over the whole frame, and shadows are the scene's `[living] shadows`, one choice for every living prop.
- The pose overlay labels only that species' trees, so you can see which ones you're changing, and the clock readout follows one of them.

**Props** groups the trees by species, each group folded under its name and count, and a filter narrows them to a name or a species and opens what it finds. A group's **tune** picks that species above, and a tree's name picks that tree, as a click on it in the world would. **As loaded** puts every species' own values back as the scene set them, panel edits included.

**Freeze** stops the clock everything woozy runs on, and nothing else: the game goes on, so you can walk around a held pose. Knobs still work, and echoes and variance show at once. **Step** then moves every prop on by exactly one beat, however long a beat is where it stands, which you can read off the clock: `beat 4.753` becomes `beat 5.753`.

**Pose overlay** labels each prop in the world with its lineage and the two poses it's between (`L8  4>5`), after a dial whose needle goes round once a beat. A label that would land on a nearer one stays quiet.

**Presets** saves every knob the props agree on as `wooze/<name>.wooze.toml`, beside the scene or at its game's root, with a `[living.species.<spec>]` table for each species that has values of its own, and says what to write in a scene to load it, and which of the scene's own values would still win over it. **Load** takes one of those or a [built-in](../concepts/procgen.md#the-wooze-field), which holds the clock's knobs only. Each species a file names gets exactly that table's values: what it had that the table doesn't say goes back to the layers below. **As loaded** puts everything back as the scene set it, the grove's values and every species'.

**Commit to File** writes the look into the scene itself: each species' values to its `[living.species.<spec>]`, and the grove's to `[wooze]`, `[living]` and the boil's three keys in `[post_process]`. It writes only what the file doesn't already say, one line a value, and leaves every other line, comment and the order of the file as they were, so a commit reads as a short `git diff`. A cleared species value is taken out, and a species table left empty goes. A level with values the file doesn't have wears a `*` on the **Tuning** row (`Global *`, `grove_thorn 11 *`), the line beside the button counts them, and hovering the button lists each one. Two cases are said rather than written: a scene with no `[post_process]` keeps its boil unwritten, since making one would turn passes on, and a value taken out of the scene that a preset the scene names still sets is named, to take out there too. On the web a commit is an error, as saving a preset is. Scripts commit with `commit_living()`. The file's format is in [Saved presets](../concepts/procgen.md#saved-presets). Scripts can do all of this too: [Living Props API](../concepts/scripting.md#living-props-api).

The status line says how the rings are taking it, and turns red if a frame has ever gone short of a pose. A step far below a frame's worth of poses can outrun any budget, and that's what it would show. The same counts close a run: `--exit-after` prints `frames missing a pose in use` and `kept their last bones`.

#### Picking a tree in the world

When one tree looks wrong you're looking at the tree, not at its row, and you may not know its species. With the panel open, click it.

![Woozy Grove with oak_06 picked: a ring on the ground under it and fainter ones under the other oaks, its window beside it with its clock, the zone it stands in and every value it reads with the layer it comes from, and the panel turned to grove_oak](../images/living-pick.png)

- **The panel turns to its species**, as picking it under **Tuning** would, and the clock readout follows that tree. Its name is at the top of the panel with a **×** to let it go.
- **A ring lies on the ground under it**, at its crown's reach, and a fainter one under every other tree of its species in view, so you can see what a species slider will change.
- **A window hangs beside it**, joined to its crown by a thread: its name, species and lineage, its clock, the pose it's on, the zone it stands in (or none), and every value a species can set as this tree reads it, each with the layer it comes from. These are the values and labels `flint render --report json` gives the same prop: `spec`, `entity`, `global`, `zone:<name>` or `species`. The window follows the tree as you move, keeps on screen and out from under the panel, and while the tree is off screen it isn't drawn and the panel says `off screen` instead.
- **The window's sliders set its species' own values**, the same as the panel's at that species: the tree's species changes and no other species does, frozen or running. A `species` mark has its **×** here too. There are no per-tree values: a slider changes every tree of the species.

A click is the picker's only while the Living Props panel is open and the cursor is free, and only when it lands on a tree. Anywhere else it goes to the game as before. With the cursor captured, `F8` picks the tree at the view centre. The pick is in screen space, since living props have no colliders: each tree is its trunk line from foot to crown top, widening to its crown's reach, and the nearest one under the cursor wins. A wide crown in front can win over the trunk you meant, so `Shift+F8` steps through the grove by name. `Escape` lets go first; the next `Escape` releases the mouse as usual. Picking works while frozen, so you can walk around a held pose with it picked.

Nothing is drawn or computed for picking until a tree is picked.

#### Comparing two presets (A/B)

Whether one look reads better than another is easier to judge with both in front of you than with one remembered. **A/B** puts two presets on the same grove, from the same camera, at the same moment.

![Woozy Grove split: the scene's own look on the left, the built-in morph on the right, frozen at the same moment](../images/living-ab-split.png)

Pick **A** and **B** from the presets on offer, or **as it was** for A: the knobs as they stand when the comparison starts, so a look you've been tuning can be put beside a saved one. Then **Compare**. A preset is laid over the scene as it loaded, each species with its own values, so two presets differ only in what they say, never in what you'd turned before. `F6` and `F7` start a comparison of the picks too, and with nothing picked they compare the knobs as they stand with `linklater`.

- **`F6` (Show B / Show A)** flips the whole view to the other preset. Nothing else moves: same camera, same clock. With the clock frozen (`F5`), what changes on screen is exactly what the two presets differ in. Two copies of one preset flip with 0 pixels changed, and a flip and back is the frame you started from, to the bit.
- **`F7` (Split)** shows both at once, A on the left and B on the right of a hairline seam. Each half is the same pixels as a whole frame of its preset at that moment.
- The knobs above tune the side that's shown, or in a split the side with the dot by its name. **Stop** ends the comparison and keeps that side.

Each side has its own living props (the same trees, forked), its own wooze field and boil clock, its own shallow wooze and its own shading boil. Both run on the same clock, and while compared a **Step** moves both on by one beat of the side that's shown. They share one pose cache, since a pose doesn't depend on any knob. Zones stay with the scene, so both sides have them.

What it costs, on the 40-oak bench with six echoes each, in release, uncapped at 1600 x 900:

| Run (30 s each, two rounds) | Median frame | p90 | Frames over 1.5x the median | Blending and upload |
|---|---|---|---|---|
| No comparison | 5.0, 5.5 ms | 6.5, 7.3 ms | 156, 161 | 2.1, 2.4 ms |
| Comparing, A shown (B kept up to date) | 4.7, 5.2 ms | 7.7, 8.6 ms | 688, 724 | 2.1, 2.3 ms |
| Flipping four times a second | 6.9, 6.2 ms | 13.0, 10.0 ms | 777, 601 | 2.6, 2.5 ms |
| Split | 15.0, 15.8 ms | 21.1, 22.0 ms | 80, 98 | 2.9 + 3.2, 3.1 + 3.3 ms |

The hidden side made almost none of its poses: 2,363 of 2,363 came from the scene's cache in the first round. Keeping it costs little on average and makes the frame less even. A flip writes about what an ordinary frame of this bench already does, since all 40 oaks move every frame (257 bone writes). A later run of three rounds, on a machine that had slowed to an 8 to 12 ms median, found flipping four times a second no slower than holding either side (7.5 to 9.0 ms against 8.0 to 12.3). So the flip row's higher median above is the machine drifting, not the flips. A split takes the frame from about 190 fps to about 62 in those rounds, and from 4.4 to 10.9 ms (about 92 fps) in a later pair on a cooler machine: 2.5 to 3 times the frame. Everything is drawn twice, both sides blend every bone every frame, and the second side is extracted again.

A flip writes every bone of the side it shows once, since the buffers held the other's. A split draws the frame twice, in two submissions: the bones and the boil reach the GPU through the queue's writes, and one submission would show the second side's to both. While split, both sides write every bone every frame, since the buffers change hands twice a frame.

From a script: [`compare_living`](../concepts/scripting.md#living-props-api) and the rest. From the command line, `flint-player <scene> --compare A,B` starts with a comparison and `--split` with it split (both are the living package's flags, listed under "Living props" in `flint-player --help` and `flint play --help`, and only in a build with the package). `--compare ,linklater` is the knobs as the scene loaded them against `linklater`. With `--exit-after`, the report adds the hidden side's rings and blending.

## Live Mirror and Write-Through

Every panel follows one ownership model:

1. While the panel is **clean** its `sync` refreshes it from live engine state every frame. What you see is the truth about the current value, including values a script is driving.
2. When you **edit** a field the panel becomes dirty. Its `sync` applies the panel's state back to the engine, routing expensive work by per-group change flags (a post-config upload is cheap; a shadow-pass rebuild or a debug-mode pipeline swap is not), then clears the dirty flag.
3. Fields a script stamps each frame are visibly **reclaimed** on the next frame. The panel does not pretend to own a value it does not own.

```mermaid
flowchart TB
    s(["each frame, before the panels draw:<br/>the panel's sync"]) --> q{"edited since the last sync?"}
    q -- "no: clean" --> rd["read the live values<br/>into the panel"]
    q -- "yes: dirty" --> wr["write the panel's values<br/>back to the engine"]
    wr --> cl["clear the dirty flag"]
    rd --> draw["the panel draws<br/>moving a control makes it dirty"]
    cl --> draw
    draw --> nx(["the next frame"])
    draw -. "Commit to File" .-> f["the scene file<br/>the panel's fields, the rest untouched"]
    class f file
```

For the render panel the player adds **Freeze script post overrides**: while frozen, script and ladder stamps on the post fields are skipped so panel edits stick. It is a tuning aid, not a way to override a game.

**Commit to File** on a scene-component panel writes its current values back into the scene TOML through the scene document patcher, field by field, keeping the rest of the file untouched. Values a game script owns each frame (a day counter, a published factor) are deliberately never committed.

## Adding a Panel from a Game

A game that wraps the player adds its own panels through its [extension](player-extensions.md) ([ADR 0107](https://github.com/chrischaps/Flint/blob/main/docs/adr/0107-debug-panels-from-the-game.md)). Name them in `debug_panels`, and draw each one's contents in `debug_panel_ui`:

```rust
impl PlayerExtension for MyGame {
    fn debug_panels(&self) -> Vec<String> {
        vec!["Net".into(), "Economy".into()]
    }

    fn debug_panel_ui(&mut self, name: &str, ui: &mut egui::Ui) {
        match name {
            "Net" => {
                ui.label(format!("RTT {:.0} ms", self.net.rtt_ms()));
                ui.label(format!("{} msgs/s in", self.net.rate_in()));
            }
            "Economy" => self.economy.debug_ui(ui),
            _ => {}
        }
    }
}
```

They join the engine's panels after them: F3 opens and closes them with the rest, they fold open in the same columns with their names as headings, and opening one frees the cursor. `debug_panel_ui` runs only while its panel is open, after the extension's `ui`, with the game's own state in reach: there's nothing to share through an `Arc`. The player asks for the names when it builds its panels, at each scene load and when the extension is added, and a panel open across a rebuild stays open. Without the `debug-hud` feature neither method is called.

### Inside the engine

An engine panel is any type implementing the `DebugPanel` trait, the kernel's `flint_package::panels::DebugPanel` (re-exported by `flint-debug-ui`), so a package adds its own without depending on the debug-hud package:

```rust
pub trait DebugPanel {
    fn name(&self) -> &str;                 // egui id and title
    fn ui(&mut self, ui: &mut egui::Ui);   // draw the contents
    fn is_open(&self) -> bool;
    fn toggle(&mut self);
    fn layout(&self) -> PanelLayout { PanelLayout::SideRight }
    fn outlives_scene(&self) -> bool { false } // F4's and a game's: true
    fn sync(&mut self, ctx: &mut PanelCtx) {} // apply edits, read state back
    fn paint_world(&mut self, ctx: &egui::Context, view_proj: &[[f32; 4]; 4]) {} // flat marks over the world
    fn world_lines(&mut self, view: &WorldView, out: &mut Vec<WorldLine>) {}     // lines in the world, depth-tested
    fn weight(&self) -> u32 { 6 }           // rows tall, for the columns
    fn is_dirty(&self) -> bool;             // unapplied edits?
    fn clear_dirty(&mut self);
    fn as_any(&self) -> &dyn std::any::Any;
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any;
}
```

The run's panels are its `DebugPanels` resource, there only when the launcher lists the debug-hud package, and the package's HUD (`flint_package::hud::DebugHud`) makes, syncs and draws them. Construction follows one pattern: look for the first entity carrying the driving component, build a config from that component, and push the panel with the scene path and entity name so Commit to File knows where to write. Each frame, before the panels draw, the HUD hands every panel one `PanelCtx` (the world, the renderer and its device, the camera, the run's resources, where the particles package's Particles panel finds the `ParticleSystem`, and a `PanelHost` for what a panel tells the player: F4's freeze switch and look, a style it committed, whether particles draw), and each panel's `sync` applies its own edits. The player never asks a panel its name to know what to do with it (#744).

A package's panel for a scene is a function it adds to the kernel's `ScenePanels` point when it registers: `fn(&PanelScene) -> Option<Box<dyn DebugPanel>>`, which returns `None` for a scene that doesn't use the package. The player calls each at a scene's entry, in the order the packages registered, and skips a package the project's `[packages]` leaves out. A panel that comes and goes inside a scene (rhythm's two, the expression feed's) is pushed onto the `DebugPanels` resource by its subsystem instead.

The game's panels go through this trait too, on a small panel the player holds for each name, whose contents it draws by calling the extension.

Keep panels out of the felt experience. They are judgment-shaped by design and should never double as a HUD; the script-driven [UI](../concepts/scripting.md) is for that.

## Further Reading

- [Post-Processing](../concepts/post-processing.md): every field in the render panel
- [Lighting](../concepts/lighting.md): the lighting levers group
- [Music Sessions](../concepts/music-sessions.md): the Music Guide and Manifest Map
- [The Scene Viewer](../getting-started/viewing.md): the viewer's F4 extras
- [Profiling](profiling.md): GPU time per phase in F2, and the `profile` feature
