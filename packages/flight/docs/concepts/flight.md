# Flight

> **Package:** `flight`, a feature package: a game has `flight_controller`, `flight_input`, `flight_state`, `flight_camera` and the `flight` script module only when its `[packages]` lists `flight = "*"` ([Packages](packages.md)). It requires the `physics` package, whose `rigidbody` and `collider` carry it.

A craft is a body that flies with six degrees of freedom: it pitches, yaws and rolls about its own axes, and it moves forward, sideways and up and down along them. It is a dynamic `rigidbody` with a `collider` and a `flight_controller`. Once each fixed physics step the `flight` package works out the velocity and the spin the controls ask for and sets them on the body; Rapier's step then moves it. The model is arcade: turn rates, a grip that turns the travel to follow the nose, and a throttle that asks for a speed. There is no lift, drag or stall.

The package sets the body's velocity, so it isn't kinematic, and it doesn't push it with forces. Setting the velocity makes the model exact: a loop held for its time comes back level, where the model's own sum says, to a fraction of a millimetre. The body stays dynamic, so Rapier's solver keeps it out of walls, and the package turns on its continuous collision detection so a craft at boost speed can't pass through a thin wall between two steps. It also pushes other bodies and is pushed by them, and physics draws it between steps at any frame rate. A kinematic body would have needed its own sweep against the world, which Rapier gives a dynamic body for free. Forces would have made every rate and speed depend on the body's mass and inertia.

## A Craft in a Scene

A craft facing -Z, with no gravity, a camera behind it, and a drawn model the package banks into a turn:

```toml
[entities.ship.transform]
position = [0.0, 60.0, 0.0]
[entities.ship.rigidbody]
body_type = "dynamic"
gravity_scale = 0.0        # holds its line; with gravity it sags
mass = 800.0
[entities.ship.collider]
shape = "box"
size = [2.0, 0.6, 3.0]
[entities.ship.flight_controller]
max_speed = 40.0
boost_speed = 70.0
[entities.ship.flight_input]
[entities.ship.flight_camera]

[entities.ship_model]      # the bank child: named `model`, or `<craft>_model`
parent = "ship"
[entities.ship_hull]
parent = "ship_model"
bounds = { min = [-0.4, -0.25, -1.5], max = [0.4, 0.25, 1.5] }
```

The body never rolls into a yaw. The package rolls its `bank_child` instead, up to `bank` degrees at full yaw, drawn between steps, so the model leans into a turn and the body's axes stay what the controls mean. An empty `bank_child` turns this off.

## One Frame of a Craft

```mermaid
flowchart TB
    subgraph fixed["each fixed step, 1/60 s: none, one or several a frame"]
        direction TB
        rd["the tuning and flight_input are read<br/>a steer toward a point becomes a stick"] --> md["the turn rates ease toward the stick's<br/>the travel turns toward the nose<br/>the speed eases toward the throttle's"]
        md --> set["the body's velocity and spin are set"]
        set --> rp["Rapier integrates the body<br/>and keeps it out of the walls"]
        rp --> cam["the flight camera takes a step"]
    end
    pre["PreScripts<br/>flight_state written from the last step<br/>a player's actions and pointer written to flight_input"] --> scr["scripts run<br/>they read flight_state<br/>and write flight_input"]
    scr --> rd
    cam --> view["View<br/>the eye placed between the camera's last two steps"]
    view --> ph["Physics<br/>the bank child posed<br/>a frame's steer let go"]
    class pre,rd,md,set,rp,cam,view,ph pkg
    class scr you
```

<p class="diagram-key"><span class="pkg">the flight and physics packages</span><span class="you">your scripts</span></p>

## Flying It: `flight_input`

`flight_input` is read every fixed step. A player's bindings and a script write the same fields, so a player and an AI fly the same craft the same way.

- **`stick`** `[pitch, yaw, roll]`, each -1 to 1: pitch up, yaw right and roll right are positive. Each is a share of `pitch_rate`, `yaw_rate` and `roll_rate`.
- **`throttle`**, -1 to 1: with the assist on, -1 asks for `min_speed`, 0 for `cruise_speed` and 1 for `max_speed`. With it off, it is thrust along the nose.
- **`strafe`**, -1 to 1: a sideways speed, up to `strafe_speed`, right positive.
- **`boost`**: asks for `boost_speed`.
- **`steer_toward`** with **`steering`**: a point to turn the nose toward. `flight_steer_toward` sets both; see below.

A craft whose `pilot` is `"player"` (the default) has its fields filled before scripts run, from the actions `pitch`, `yaw`, `roll`, `thrust`, `strafe` and `boost` (the input config binds them; `flight_controller.actions` renames them, `{ thrust = "throttle" }`) and from the pointer. The pointer is a virtual stick once it has moved from where it was when the scene began: its offset from the screen's centre, past `mouse_dead_zone`, out to `mouse_range` of half the screen's height, shaped by `mouse_curve`. `mouse_x` says whether its left and right yaw or roll, and `invert_pitch` turns every pitch over. A craft whose `pilot` is `"script"` is left alone: a script writes its fields.

## What It Is Doing: `flight_state`

Written before scripts run, from the last step: `speed`, `velocity`, `forward` and `up` (the craft's axes in the world), `rates` (degrees a second, signed as the stick is), `target_speed`, `boosting`, and `contact`, `contact_normal` (pointing at the craft), `contact_entity` and `impact` (the hit's velocity change, m/s) while it touches something.

## The Model: `flight_controller`

Every field is read each step, so an inspector edit or a script's `set_field` takes effect on the next step.

- **Turning.** `pitch_rate`, `yaw_rate` and `roll_rate` are degrees a second at full stick, about the craft's own right, up and nose. The rates follow the stick through a lag at `turn_response` a second, whose gain is one: a stick held for t seconds turns the craft rate times t in all, however quickly the rate builds and dies away. That is why a loop held 4 s at 90 degrees a second comes back level.
- **The assist** (`assist = true`, the flight computer). The throttle asks for a speed, and the speed along the nose eases toward it at `acceleration`. `grip` a second is how fast the travel turns to follow the nose, keeping its speed: 0 is Newtonian drift, 4 to 10 an arcade aircraft.
- **Assist off.** The throttle is thrust along the nose at `acceleration`, and the craft keeps its velocity while the nose turns freely: a spacecraft that can fly backwards along its line. The speed is held under `max_speed`, or `boost_speed` while boosting.
- **`auto_level`** a second rolls the craft back to wings level when the roll and pitch sticks are let go. It fades out as the nose points up or down, where level means nothing. 0 turns it off.

## Scripts: an AI Pilot

The `flight` module:

- `flight_steer_toward(entity, x, y, z)` turns the craft's nose toward a point for this frame's steps. At each step the package works out the pitch and yaw that settle the nose on the point without swinging past it, so the steer is closed-loop at the fixed rate. The roll is left to the stick and `auto_level`. It returns the angle between the nose and the point in degrees, or -1 when the entity is no craft. Call it every frame you want it; the package lets it go after the frame's steps.
- `flight_velocity(entity)` is the body's velocity, `[x, y, z]` m/s, as of the last step.

A wingman that keeps station behind the lead's right wing:

```rhai
fn on_update() {
    let me = self_entity();
    let lead = get_entity("lead");
    let state = get_component(lead, "flight_state");
    let p = get_position(lead);
    let f = state.forward;
    // 10 m behind the lead, steered at a point 30 m down its line
    flight_steer_toward(me, p.x + f[0] * 20.0, p.y + f[1] * 20.0, p.z + f[2] * 20.0);
    set_field(me, "flight_input", "throttle", 0.0);
}
```

The example's own wingman also sets its station off the lead's wing and its throttle by how far ahead the station is.

## The Camera: `flight_camera`

A craft with `flight_camera` is the player: the game is played as it, and the camera follows it from behind along the craft's own axes. It sits `distance` behind and `height` above, pulled back up to `speed_pullback` more as the speed rises toward `boost_speed`, and looks at a point `look_ahead` metres down the nose, led into a turn by `turn_lead` seconds of the turn. Its orientation is a quaternion eased toward the craft's at `lag` a second and its roll at `roll_lag`, so it swings through the top of a loop without flipping and follows a roll a little behind it. The field of view widens from `fov` by up to `fov_speed` degrees with speed, at `fov_rate`. A jump of more than `cut_distance` in one step is a cut.

The camera takes a step with each physics step, and the eye is placed between its last two, as physics draws the craft. So at 144 Hz the craft holds still in the frame while the world moves past it on every frame.

A script shapes the shot for one frame at a time with `shake` (metres right, up and degrees of roll), `fov_kick`, `cut` and `release` (the camera lets go of the eye and a script's camera has it). The package puts them back after the frame.

## The Example

`packages/flight/examples/pillar_sea/` is a sea of sandstone pillars at dawn with three gates down a clear corridor, a coral craft you fly, and a teal wingman a script flies. Its playtest flies a loop and a roll down the corridor:

```text
flint playtest packages/flight/examples/pillar_sea/pillar_sea.scene.toml \
  --input-script packages/flight/examples/pillar_sea/playtests/loop_and_roll.input \
  --test-script packages/flight/examples/pillar_sea/playtests/referee.rhai \
  --timeout 20
```

The referee sums the flight model step by step, in the plane of the loop, and holds the craft to it on every frame: where it is, its nose level after the loop, its wings level after the roll, never off its line sideways, touching nothing. The wingman has to stay with it.
