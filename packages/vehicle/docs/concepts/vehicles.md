# Vehicles

> **Package:** `vehicle`, a feature package: a game has `vehicle`, `vehicle_wheel`, `vehicle_input`, `vehicle_state` and the `vehicle` script module only when its `[packages]` lists `vehicle = "*"` ([Packages](packages.md)). It requires the `physics` package, whose `rigidbody` and `collider` carry it.

A vehicle is a body on wheels that physics carries. It is a dynamic `rigidbody` with a `collider` for its chassis, and its children with `vehicle_wheel` are its wheels. Once each fixed physics step, the `vehicle` package casts a ray down from every wheel, pushes the body up on a spring, and turns the tyres' friction into drive, braking and cornering, through Rapier's raycast vehicle. On top of that sit **assists**, forces that pull the body toward arcade handling: a turn rate it holds, sideways grip, staying upright. Each assist is a tuning field, and 0 turns it off. With every assist at 0 the vehicle is a plain raycast car.

Because it is a body, a wall, another vehicle or a ramp is a contact, not a script. Because it steps at the fixed rate (1/60 s), it handles the same at 30 frames a second as at 144. The same scripted input played at 1/30 s and 1/144 s frames ends in the same place after 86 m of driving, to the bit (`crates/flint-player/tests/vehicle.rs` allows 0.25 m). A frame still decides when its input lands: a key pressed on a 1/30 s frame drives both of that frame's steps, so an input change can land one step (16.7 ms) apart at two frame rates. Why this model and not a port of an arcade kart, and what the prototype measured, is [ADR 0140](https://github.com/chrischaps/Flint/blob/main/docs/adr/0140-the-vehicle-package.md).

## A Vehicle in a Scene

A kart that faces -Z, with the front wheels steering and the back ones driving:

```toml
[entities.kart.transform]
position = [0.0, 0.7, 0.0]
[entities.kart.rigidbody]
body_type = "dynamic"
gravity_scale = 2.04          # FlintKart's heavier fall
[entities.kart.collider]
shape = "box"
size = [1.2, 0.5, 2.0]
[entities.kart.vehicle]
top_speed = 33.0
accel = 16.5
[entities.kart.vehicle_input]

[entities.wheel_fl]
parent = "kart"
[entities.wheel_fl.transform]
position = [-0.55, 0.0, -0.75]   # where the spring hangs, in the kart's frame
[entities.wheel_fl.vehicle_wheel]
steer = true

[entities.wheel_rl]
parent = "kart"
[entities.wheel_rl.transform]
position = [-0.55, 0.0, 0.7]
[entities.wheel_rl.vehicle_wheel]
drive = true
handbrake = true
```

and the same for the two right-hand wheels at `x = 0.55`. A wheel's ray hangs `rest_length + radius` (0.35 + 0.275 m) down the body from its position. The ray starts inside the chassis box, so the package leaves the vehicle's own body out of the cast, and every sensor too.

The package sets the body's mass (`vehicle.mass`, replacing the rigidbody's), its centre (`center_of_mass`, 0.25 m low by default) and the inertia of the collider's box. `rigidbody` has no fields for the last two.

With `pose = true` (the default) the package writes each wheel child's transform after the steps: down on its spring, turned by the steering, rolled by its spin. A model under the wheel entity then turns with it. With `pose = false` the game poses its own wheels.

## One Frame of a Vehicle

The package touches a vehicle at four places in [the frame](../architecture/frame.md#the-stages-of-tick). Scripts sit between the first and the second, which is why they read a state one step old and write an input the same frame's steps use.

```mermaid
flowchart TB
    subgraph fixed["each fixed step, 1/60 s: none, one or several a frame"]
        direction TB
        rd["the tuning and vehicle_input are read"] --> wh["the raycast wheels:<br/>springs, drive, brakes, tyre friction"]
        wh --> as["the assists, and a one-shot push"]
        as --> rp["Rapier integrates the body"]
    end
    pre["PreScripts<br/>vehicle_state written from the last step<br/>a player's actions written to vehicle_input"] --> scr["scripts run<br/>they read vehicle_state<br/>and write vehicle_input"]
    scr --> rd
    rp --> view["View<br/>the chase camera places the eye"]
    view --> ph["Physics<br/>each wheel child is posed<br/>the input's modifiers go back to neutral"]
    class pre,rd,wh,as,rp,view,ph pkg
    class scr you
```

<p class="diagram-key"><span class="pkg">the vehicle and physics packages</span><span class="you">your scripts</span></p>

The sections below follow that order: the input a step reads, the state it leaves, the tuning it reads on every step, and the camera.

## Driving It: `vehicle_input`

`vehicle_input` is read once each fixed step. A player's bindings and an AI write the same fields, so the two share one path.

- **Driving**: `throttle` (-1 to 1, below 0 reverses), `brake` (0 to 1; near a standstill it reverses instead), `steer` (-1 to 1, positive right), `handbrake` and `hold` (brakes on and the rest ignored, for a countdown or a finish).
- **Modifiers**, how a game shapes the drive without forking it: `grip_scale`, `turn_scale`, `speed_scale`, `speed_bonus` (m/s on the cap), `accel_bonus` (m/s²; negative bleeds speed), `slip_target` (degrees the nose is held off the travel heading, a drift) and `spin` (a yaw rate that replaces the assist's target, a spinout). The package puts them back to neutral after each frame's steps, so a game writes them on every frame it wants them.
- **One-shot**: `push`, a velocity change in the body's frame (m/s, x right, y up, z forward). The next step applies it once and zeroes it. A hop is `push = [0, 6, 0]`.

`vehicle.driver` says who fills the driving half. With `"player"` (the default) the package writes `throttle`, `brake`, `steer` and `handbrake` before the scripts run, from the actions `vehicle.actions` names (`{ throttle, brake, steer, handbrake }`, by default `accelerate`, `brake`, `steering` and `drift`), shaping a stick by `steer_curve`. A script can still override them in `on_update`. With `"script"` the package never writes them, and the driving is an AI's, a replay's or a network peer's:

```rhai
fn on_update() {
    let me = self_entity();
    let state = get_component(me, "vehicle_state");
    // Steer back toward the heading the AI wants, 30 degrees off is full lock
    let off = get_field(me, "ai", "want_yaw") - state.yaw;
    set_field(me, "vehicle_input", "throttle", 1.0);
    set_field(me, "vehicle_input", "steer", clamp(-off / 30.0, -1.0, 1.0));
    if get_field(me, "ai", "boosting") {
        set_field(me, "vehicle_input", "speed_bonus", 10.0);   // again every frame
    }
}
```

A value a script writes in `on_update` reaches the same frame's steps. A frame of 1/30 s runs two steps on the same input, and one of 1/144 s runs none or one.

## Reading It: `vehicle_state`

The package writes `vehicle_state` before the scripts run: `speed` (signed, along the body), `velocity`, `forward`, `lateral_speed`, `slip_angle` (degrees, positive with the nose right of the travel heading), `yaw` (degrees: 0 faces -Z, positive turns left), `yaw_rate`, `yaw_target` (the rate the yaw assist pulled toward), `accel_long` and `accel_lat`, `grounded`, `wheels_grounded`, `airborne_time`, and the chassis' contacts: `contact` (it touches something other than the ground under its wheels, which is told by the way a touch faces: within 45 degrees of the way the wheels stand it is ground, so a wall of the same mesh as the road is still a contact), `contact_normal`, `contact_entity` and `impact` (the closing speed, in m/s, as the contact began). Each wheel's `vehicle_wheel` gets `contact`, `ground` (the entity under it, or -1), `normal`, `compression` (0 to 1) and `slip`.

The state comes from the body as the last fixed step began, so it is one step (16.7 ms) stale. Scripts can't yet be lent physics after the steps ([#1647](https://github.com/chrischaps/Flint/issues/1647)).

## Tuning

`vehicle` holds the tuning, and the step reads it every step, so an inspector edit, a slider or a `set_field` takes effect at once.

| Group | Fields |
|---|---|
| Drive | `top_speed`, `accel`, `brake`, `reverse` (a fraction of top speed and accel), `drag` (with `accel` it sets the top speed: 16.5 / 0.5 = 33 m/s), `air_drag` (the share of `drag` kept with no wheel down: 1 by default; 0 for an arcade kart, whose hop or jump then costs no speed), `overspeed_decay`, `mass`, `center_of_mass` |
| Steering | `turn_rate_low` and `turn_rate_high` (degrees a second, at standstill and at top speed), `min_turn_radius`, `steer_response` (full locks a second), `steer_curve` |
| Assists | `grip` (sideways speed scrubbed a second), `yaw_assist` (how fast the yaw rate is pulled to the turn-rate curve), `air_control` (the share of the yaw assist that still steers with fewer than two wheels down, about the world's up, and with no wheel down the travel turns with the nose by the same share, so a steered hop lands going where it points: 0 by default; 1 steers a hop as on the ground), `pivot` (how far it turns in place near a standstill: 0 by default, below), `upright`, `scrub` (speed lost to slip, 0 by default) |
| Tyres and springs | `tyre_grip`, `suspension_stiffness`, `suspension_damping`, `suspension_travel` |
| Control | `driver`, `actions` |

The steering geometry asks for the path the turn-rate curve would drive, and the yaw assist holds it there. FlintKart's `kart_physics` names carry over: `top_speed` is its `max_speed`, `accel` its `acceleration`, `brake` its `brake_decel`.

A drift is a `slip_target` with a lower `grip_scale`. While a slip target is held, `grip_scale` also slides the tyres: their side friction takes the same scale, so the nose held off its travel isn't braked by four tyres gripping sideways. Without a slip target (sand, grass) the tyres grip as they always do.

**Turning in place.** A vehicle can't pivot at a standstill by itself: turning on the spot slides every tyre sideways, and the tyres hold. Pinned square on a wall at full lock and full throttle, the test kart with a box chassis doesn't turn at all, and with a round one it turns 6° in a second, against the 55° the turn-rate curve asks for. A real car reverses off a wall. For an arcade kart, set `pivot = 1.0`: with the throttle on and the wheel turned, the tyres give up their side friction, and the engine gives up the share of its push that goes into whatever the nose is against. Both are needed, because an engine pressing the nose on the wall holds it there by itself. A front wheel that swings into the wall as the kart turns doesn't stand on it either, where its spring would throw the kart back. Full lock then turns the kart at least 32° (box) or 41° (round) in the first second, and by two and a half it is clear of the wall and driving away.

The assist makes way for the turn the steering asks for, and is full from a quarter of the lock: half lock turns the kart about half as fast. It eases out between 1 and 2.5 m/s, the speed from which rolling wheels keep up with the curve, so it leaves driving alone. It needs the throttle forward, so a parked vehicle stays put when its wheel is turned, and reversing is as it was. A value between 0 and 1 is a weaker assist: at 0.5 a box chassis at full throttle still does not turn ([#1675](https://github.com/chrischaps/Flint/issues/1675)).

FlintKart drives every kart on the package (#1630): the drift, hop, boost, items, slipstream and surface are its own script on top, through the modifiers, with `air_control = 1` and `air_drag = 0` so its hop steers and keeps its speed as its arcade kart's did. Its chassis is a capsule laid along the kart over the tyres: a box flush against a wall can't turn without a corner going into it, and a chassis shorter than the tyres lets a front wheel's ray stand on the wall.

## The Chase Camera: `chase_camera`

A `chase_camera` on a vehicle makes it the one the game is played as, and the camera follows it from behind and above, looking a little ahead, with no camera script (#1631). The package places the kernel's eye at the frame's `View` stage, so the camera, the listener and the scripts' player (`on_interact`, `find_nearest_interactable`) follow it, and the controls line lists the vehicle's actions. With several, the first by name is chased. A script that plays as someone else for a while (the driver on foot) says so with `set_player(id)`, and that stands until a script says another: the chase camera names its vehicle only when it starts to chase it (#1667).

```toml
[entities.kart]
vehicle = { top_speed = 24.0 }
vehicle_input = {}
chase_camera = { distance = 7.0, height = 3.2 }
```

Its defaults are FlintKart's chase camera's: 8 m back and 4 m up, looking 4 m ahead at 1 m up, closing on that spot at 5 a second and aiming ahead by 0.7 of the trail that lag leaves. Speed pulls it 1.2 m further back and 0.5 m lower, and widens the field of view from 62 degrees by 16. It follows the direction of travel once moving forward (`travel`), so a drift's slide doesn't swing it out over the inside of the turn, and leans 0.012 rad against the steering at top speed. Holding `look_back` swings it round in front. A move further than `cut_distance` (6 m) in one step, past what the speed explains, is a respawn, and the camera cuts there.

**It moves once a fixed step**, from the pose that step left, not once a frame. A vehicle's body is written back once a step, so a camera eased each frame slides on through the frames that have no step (most frames at 144 Hz) while the vehicle holds still, and the vehicle judders on the screen. Measured on the test track's lap at 1/144 s frames, the kart's frame-to-frame jitter on a 1280 x 720 screen was a median 4.3 px with the old script camera and 0.09 px with this one. The same drive ends on the same eye, to the bit, at 30, 60 and 144 frames a second.

The rest of its fields are modifiers, like `vehicle_input`'s: the package puts them back to neutral after each frame's eye, so a game writes them in `on_update` every frame it wants them.

| Field | What it does |
|---|---|
| `offset` | Metres added to where it wants to be, along the heading: x right, y up, z further back (a drift's swing out) |
| `roll` | Radians added to the roll's target (a lean into a drift) |
| `fov_bonus` | Degrees added to the field of view's target (a boost, a brake's narrowing) |
| `fov_kick` | Degrees added on top, unsmoothed (a boost's punch) |
| `shake` | A shake in the camera's own frame: x metres right, y metres up, z radians of roll |
| `cut` | Cut to where it wants to be this frame |
| `release` | Place no eye this frame: the scripts' camera has the shot and the listener, and the chase camera keeps following, ready to take over |

FlintKart's `chase_camera.rhai` keeps only what is FlintKart's: the start-line flyover and the finish orbit (each frame it writes `release` and sets the camera itself), and the drift swing, boost kicks, impact shake, post-processing and fog through the modifiers.

## The `vehicle` Module

Most of a vehicle is in its components. The module adds what a component can't say, and is enabled in a scene that has a `vehicle`:

<!-- script-api:begin module:vehicle -->
<!-- Generated by `flint script api --book` from the engine's declarations (crates/flint-script/src/api/, or the ScriptModule of a feature that owns its module): edit the doc there, not here. CI's headless job runs --check-book. -->

| Function | Returns | Description |
|---|---|---|
| `vehicle_place(id: entity, x: num, y: num, z: num, yaw: num)` | — | Move a vehicle there (its parent's space, as \``set_position`\`), facing yaw degrees (0 faces -Z, positive left), at rest: a respawn or a restart, carried out by this frame's first physics step. |
| `vehicle_wheels(id: entity)` | `array`: one map a wheel, in the children's order; empty for an entity that isn't a vehicle | A vehicle's wheels, each a map of its entity, contact, ground (an id or -1), normal, compression (0 to 1), slip (degrees), steer and drive. |
| `vehicle_ids()` | `array`: their ids, in id order | The scene's vehicles. |

<!-- script-api:end -->

`vehicle_place` is carried out by this frame's first fixed step: its command is taken before the steps ([#1648](https://github.com/chrischaps/Flint/issues/1648)). It is what a script could do itself: it writes the vehicle's transform (as `set_position` and `set_rotation_quat` do), which physics carries over to a dynamic body at the step ([#1650](https://github.com/chrischaps/Flint/issues/1650)), and zeroes its velocity and spin (`set_velocity`, `set_angular_velocity`). It also starts the vehicle's controller afresh: the wheels straight, and no acceleration read from the jump.

## The Vehicles Panel

With the debug-hud package in the build, F3 has a Vehicles panel in a scene with a vehicle. It shows each vehicle's speed, slip and yaw rate against the assist's target, and each wheel's contact, spring and slip. It also has sliders for the drive, assists, tyres and springs, which write `vehicle` and so drive the next step. A build without debug-hud has no panel.

## The Test Track

The package ships an example, `packages/vehicle/examples/test_track/`: one small lap that a playtest drives, and the regression test every change to the package runs. A start straight north, a hairpin, a back straight with a 12 degree ramp on it, a patch of sand, and a closing turn back over the line. Every piece is a static box, so the playtest needs no `--render`. The sand is the game's, not the package's: `scripts/surfaces.rhai` scales each vehicle's `grip_scale`, `speed_scale` and `accel_bonus` by the share of its wheels on it, every frame, which is how a game shapes the drive without forking it. The kart's `chase_camera` follows it in `flint play`, with no camera script.

![The kart halfway round the test track's hairpin, its front wheels steered](../images/vehicle-mid-corner.png)

*The kart 4.9 s into the playtest's lap, at 12.3 m/s halfway round the hairpin, the front wheels steered and each wheel posed on its spring by the package. The pose is the playtest's, written into a frozen copy of the scene, and the picture is the golden `vehicle-mid-corner`.*

```bash
flint play packages/vehicle/examples/test_track/test_track.scene.toml
flint playtest packages/vehicle/examples/test_track/test_track.scene.toml \
  --input-script packages/vehicle/examples/test_track/playtests/lap.input \
  --test-script packages/vehicle/examples/test_track/playtests/referee.rhai \
  --timeout 30
```

`playtests/lap.input` is one lap on a pad: the left stick steers (`axis LeftStickX`), the triggers drive and brake (`pull`). `playtests/referee.rhai` fails the run when the kart leaves the track (a wheel's `ground` is the runoff around it), flips (its up more than 60 degrees from the world's) or doesn't take the hairpin, the back straight and the closing turn in order and cross the line within 20 s. At the line it logs `lap_time`, `top_speed`, `longest_airtime`, `slowest_on_sand`, `least_up` and `widest_off_centre` and passes. Pass `--timeout`: the lap takes about 12 s, and since the referee calls `test_pass()`, a playtest with neither `--timeout` nor `--exit-after` fails at the default 10 s, naming the referee as the script whose verdict it waited for.

CI's headless job plays the lap at 1/60, 1/30 and 1/144 s frames (`playtests/lap_check.py`) and fails on any failed run or on laps more than 0.1 s apart, ADR 0140's tolerance. Measured when it was recorded again for #1762 (the chassis collider no longer adds its 1.2 kg to `vehicle.mass`): 12.050, 12.061 and 12.056 s, the kart at most 0.83 m off the centre line of a 7 m road and 0.65 s in the air off the ramp.

The input is a recording. A key script tuned by hand left the hairpin 3 degrees off and was on the runoff 40 m later, since nothing open-loop corrects. `playtests/pilot.rhai` is a closed-loop driver (pure pursuit on the centre line, a speed held for each part of it) that writes what it does as input-script lines, changing them only every 0.1 s and 20 ms before a 1/30 s frame. When a change to the handling is meant to move the lap, record it again (`pilot.rhai` says how) and check the referee still passes it.

## Not Yet

- The chassis' contacts are found by the package against the last step's colliders, by a query of its own.
- A road of raw triangles (a `mesh` collider with `double_sided`, or an open `profile`'s surface) stops a chassis that touches it on the edges between its faces. A swept box or closed `profile` doesn't ([#1674](https://github.com/chrischaps/Flint/issues/1674)): the kart of `a_fast_descent_onto_the_flat_keeps_its_speed_on_a_trimesh_road` brings 27.6 m/s off a 22 degree hill onto the flat and keeps it, where raw triangles took it to 0.
- A scene hot reload re-parses the scene and makes its vehicles again.
