//! The vehicle on a plane, stepped as the player steps it: physics'
//! `fixed_update_in` over the run's resources it is in (#1616), the
//! subsystem's `fixed_update` inside it, and the
//! frame's stages around the steps.

use super::model::Vehicle;
use super::Vehicles;
use crate::{VEHICLE_INPUT, VEHICLE_STATE, VEHICLE_WHEEL};
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_package::{FixedCtx, Resources, Subsystem};
use flint_physics::PhysicsSystem;
use flint_runtime::{EventBus, Eye, InputState, PlayerView, StateConfig};

const STEP: f64 = 1.0 / 60.0;

fn table(text: &str) -> toml::Value {
    toml::Value::Table(text.parse::<toml::Table>().expect("test TOML"))
}

fn put(world: &mut FlintWorld, id: EntityId, component: &str, text: &str) {
    world
        .set_component(id, component, table(text))
        .expect("component set");
}

/// A 1 km ground slab, its top at y = 0.
fn ground(world: &mut FlintWorld) -> EntityId {
    let g = world.spawn("ground").unwrap();
    put(world, g, "transform", "position = [0.0, -0.5, 0.0]");
    put(world, g, "rigidbody", "body_type = \"static\"");
    put(
        world,
        g,
        "collider",
        "shape = \"box\"\nsize = [1000.0, 1.0, 1000.0]\nfriction = 0.8",
    );
    g
}

/// The prototype's kart (ADR 0140): a 1.2 x 0.5 x 2 m chassis 0.7 m up,
/// front wheels steering, back wheels driving, driven by a script.
fn kart(world: &mut FlintWorld, name: &str, at: [f32; 3], extra: &str) -> EntityId {
    let k = world.spawn(name).unwrap();
    put(
        world,
        k,
        "transform",
        &format!("position = [{}, {}, {}]", at[0], at[1] + 0.7, at[2]),
    );
    put(
        world,
        k,
        "rigidbody",
        "body_type = \"dynamic\"\ngravity_scale = 2.04",
    );
    put(
        world,
        k,
        "collider",
        "shape = \"box\"\nsize = [1.2, 0.5, 2.0]\nfriction = 0.3",
    );
    put(
        world,
        k,
        "vehicle",
        &format!("driver = \"script\"\n{extra}"),
    );
    put(world, k, VEHICLE_INPUT, "");
    for (i, (x, z, front)) in [
        (-0.55, -0.75, true),
        (0.55, -0.75, true),
        (-0.55, 0.7, false),
        (0.55, 0.7, false),
    ]
    .into_iter()
    .enumerate()
    {
        let w = world.spawn(format!("{name}_wheel_{i}")).unwrap();
        put(
            world,
            w,
            "transform",
            &format!("position = [{x}, 0.0, {z}]"),
        );
        put(
            world,
            w,
            VEHICLE_WHEEL,
            &format!(
                "steer = {front}\ndrive = {}\nhandbrake = {}",
                !front, !front
            ),
        );
        world.set_parent(w, k).unwrap();
    }
    k
}

struct Run {
    world: FlintWorld,
    events: EventBus,
    input: InputState,
    policy: StateConfig,
    resources: Resources,
    vehicles: Vehicles,
}

impl Run {
    fn new(world: FlintWorld) -> Self {
        let vehicles = Vehicles::new(&world);
        Self {
            world,
            events: EventBus::new(),
            input: InputState::new(),
            policy: StateConfig::playing(),
            resources: {
                // Physics is the run's resource, as the player keeps it
                let mut resources = Resources::new();
                resources.insert(PhysicsSystem::new());
                resources
            },
            vehicles,
        }
    }

    /// One frame of `steps` fixed steps: state at `PreScripts`, the steps,
    /// then the wheel poses and neutral modifiers at `Physics`.
    fn frame(&mut self, steps: u32) {
        self.frame_drawn(steps, None);
    }

    /// [`frame`](Self::frame), its bodies drawn `alpha` of a step after
    /// its last one when there is one, as physics' subsystem draws them at
    /// `Stage::View` (#1683), before the chase camera's eye.
    fn frame_drawn(&mut self, steps: u32, alpha: Option<f64>) {
        self.vehicles.write_state(&mut self.world);
        self.vehicles
            .write_player_input(&mut self.world, &self.input);
        flint_physics::of_mut(&mut self.resources)
            .expect("physics")
            .begin_frame_steps(steps as usize);
        for i in 0..steps {
            let Self {
                world,
                events,
                input,
                policy,
                resources,
                vehicles,
            } = self;
            PhysicsSystem::fixed_update_in(
                resources,
                world,
                STEP,
                events,
                |resources, world, events| {
                    vehicles.fixed_update(&mut FixedCtx {
                        world,
                        dt: STEP,
                        step: (i, steps),
                        input,
                        events,
                        policy,
                        resources,
                    });
                },
            )
            .unwrap();
        }
        // `Stage::View`: the kernel forgets last frame's eye, physics draws
        // the bodies between steps, then the chase camera places this one
        if let Some(alpha) = alpha {
            flint_physics::of_mut(&mut self.resources)
                .expect("physics")
                .draw_between_steps(&mut self.world, alpha);
        }
        self.resources
            .get_or_insert_with(PlayerView::default)
            .new_frame();
        self.vehicles.place_eye(
            &mut self.world,
            &self.input,
            STEP as f32,
            &mut self.resources,
        );
        self.vehicles
            .after_steps(&mut self.world, alpha.unwrap_or(1.0) as f32);
    }

    fn eye(&self) -> Option<Eye> {
        self.resources.get::<PlayerView>().and_then(|v| v.eye)
    }

    fn seconds(&mut self, seconds: f64) {
        for _ in 0..(seconds / STEP).round() as u32 {
            self.frame(1);
        }
    }

    fn set_input(&mut self, id: EntityId, field: &str, value: toml::Value) {
        self.world
            .set_field(id, VEHICLE_INPUT, field, value)
            .unwrap();
    }

    fn state(&self, id: EntityId) -> flint_ecs::ComponentView<'_> {
        self.world.view(id, VEHICLE_STATE)
    }

    fn position(&self, id: EntityId) -> [f32; 3] {
        let t = self.world.get_transform(id).unwrap().position;
        [t.x, t.y, t.z]
    }

    fn vehicle(&self, id: EntityId) -> &Vehicle {
        self.vehicles
            .vehicles()
            .iter()
            .find(|v| v.entity == id)
            .unwrap()
    }
}

fn f(v: f64) -> toml::Value {
    toml::Value::Float(v)
}

#[test]
fn a_vehicle_settles_on_its_own_wheels_not_inside_its_chassis() {
    // Each wheel's ray starts inside the chassis box: without the body left
    // out of the cast, every wheel would hit its own collider at once
    let mut world = FlintWorld::new();
    ground(&mut world);
    let k = kart(&mut world, "kart", [0.0, 0.0, 0.0], "");
    let mut run = Run::new(world);
    run.seconds(2.0);
    let v = run.vehicle(k);
    assert_eq!(v.wheel_seen.len(), 4);
    for (i, w) in v.wheel_seen.iter().enumerate() {
        assert!(w.contact, "wheel {i} on the ground");
        assert!(
            w.compression > 0.05 && w.compression < 0.95,
            "wheel {i}'s spring is between its stops: {}",
            w.compression
        );
        assert_eq!(
            w.ground,
            run.world.get_id("ground"),
            "wheel {i} stands on the ground"
        );
    }
    let y = run.position(k)[1];
    // Hung 0.35 + 0.275 m of ray under the body's origin, the spring pressed
    assert!(y > 0.3 && y < 0.65, "rides on its springs: y = {y}");
    assert!(run.state(k).bool("grounded", false));
    assert_eq!(run.state(k).i64("wheels_grounded", 0), 4);
    assert!(
        !run.state(k).bool("contact", true),
        "the ground under the wheels is no contact"
    );
    assert!(run.state(k).f32("speed", 9.0).abs() < 0.2, "and stays put");
}

/// The body's mass, its centre in the body's frame and its principal
/// inertia, as Rapier holds them.
fn mass_of(run: &Run, id: EntityId) -> (f32, [f32; 3], [f32; 3]) {
    let physics = flint_physics::of(&run.resources).expect("physics");
    let body = &physics.bodies()[physics.body_of(id).expect("a body")];
    let props = &body.mass_properties().local_mprops;
    let (c, i) = (props.local_com, props.principal_inertia());
    (body.mass(), [c.x, c.y, c.z], [i.x, i.y, i.z])
}

fn near(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
}

#[test]
fn vehicle_mass_is_the_bodys_whole_mass_whatever_its_chassis_box() {
    // #1654: the vehicle sets its body's mass properties itself, and a
    // chassis collider at Rapier's density of 1 would add its own on top
    // (1.2 kg for this box, 12 for the big one) and pull the centre
    // towards the box's. Physics makes colliders massless (#1762), so
    // `vehicle.mass` is the mass and `center_of_mass` the centre.
    for (name, mass, com, size) in [
        ("kart", 150.0, [0.0, -0.25, 0.0], [1.2, 0.5, 2.0]),
        // Light on a big box, where a collider's share would be most of it
        ("toy", 2.0, [0.1, -0.4, 0.3], [3.0, 1.0, 4.0]),
    ] {
        let mut world = FlintWorld::new();
        ground(&mut world);
        let k = kart(
            &mut world,
            name,
            [0.0, 0.0, 0.0],
            &format!(
                "mass = {mass:?}\ncenter_of_mass = [{:?}, {:?}, {:?}]",
                com[0], com[1], com[2]
            ),
        );
        let [w, h, l] = size;
        put(
            &mut world,
            k,
            "collider",
            &format!("shape = \"box\"\nsize = [{w:?}, {h:?}, {l:?}]\nfriction = 0.3"),
        );
        let mut run = Run::new(world);
        run.frame(1);
        let (m, c, i) = mass_of(&run, k);
        assert_eq!(m, mass, "{name}: the body weighs vehicle.mass");
        assert!(near(c, com), "{name}: its centre is center_of_mass: {c:?}");
        // A solid box's inertia at that mass, nothing of the collider's
        let box_inertia = [
            mass / 12.0 * (h * h + l * l),
            mass / 12.0 * (w * w + l * l),
            mass / 12.0 * (w * w + h * h),
        ];
        let mut sorted = i;
        sorted.sort_by(f32::total_cmp);
        let mut want = box_inertia;
        want.sort_by(f32::total_cmp);
        assert!(
            near(sorted, want),
            "{name}: inertia {i:?}, the box's {box_inertia:?}"
        );
        // Still so after a second of driving on it
        run.seconds(1.0);
        assert_eq!(mass_of(&run, k).0, mass, "{name}: and stays so");
    }
}

#[test]
fn full_throttle_reaches_the_speed_cap_and_steering_right_turns_right() {
    let mut world = FlintWorld::new();
    ground(&mut world);
    let k = kart(
        &mut world,
        "kart",
        [0.0, 0.0, 0.0],
        "top_speed = 20.0\naccel = 16.5",
    );
    let mut run = Run::new(world);
    run.seconds(0.5);
    run.set_input(k, "throttle", f(1.0));
    run.seconds(6.0);
    let speed = run.state(k).f32("speed", 0.0);
    assert!(
        (speed - 20.0).abs() < 1.0,
        "held near the 20 m/s cap: {speed}"
    );
    let z = run.position(k)[2];
    assert!(z < -60.0, "drove forward along -Z: z = {z}");
    let yaw0 = run.state(k).f32("yaw", 0.0);
    assert!(yaw0.abs() < 3.0, "straight: yaw {yaw0}");
    run.set_input(k, "steer", f(1.0));
    run.seconds(0.5);
    let yaw_rate = run.state(k).f32("yaw_rate", 0.0);
    assert!(
        yaw_rate < -20.0,
        "steer right is a right turn (negative yaw rate): {yaw_rate}"
    );
    assert!(run.position(k)[0] > 0.5, "and moves right (+X)");
    let target = run.state(k).f32("yaw_target", 0.0);
    assert!(
        target < -20.0 && (target - yaw_rate).abs() < 15.0,
        "the assist pulls toward a right turn the body follows: target {target}, rate {yaw_rate}"
    );
}

#[test]
fn a_brake_at_a_standstill_reverses_and_hold_stops_everything() {
    let mut world = FlintWorld::new();
    ground(&mut world);
    let k = kart(&mut world, "kart", [0.0, 0.0, 0.0], "");
    let mut run = Run::new(world);
    run.seconds(0.5);
    run.set_input(k, "brake", f(1.0));
    run.seconds(3.0);
    let speed = run.state(k).f32("speed", 0.0);
    assert!(speed < -3.0, "reversing: {speed}");
    assert!(
        speed > -9.5,
        "at most the 0.3 reverse fraction of 30 m/s: {speed}"
    );
    run.set_input(k, "brake", f(0.0));
    run.set_input(k, "throttle", f(1.0));
    run.set_input(k, "hold", toml::Value::Boolean(true));
    run.seconds(3.0);
    let speed = run.state(k).f32("speed", 9.0);
    assert!(
        speed.abs() < 0.5,
        "hold brakes and ignores the throttle: {speed}"
    );
}

#[test]
fn every_assist_at_zero_is_still_a_car() {
    let mut world = FlintWorld::new();
    ground(&mut world);
    let k = kart(
        &mut world,
        "raw",
        [0.0, 0.0, 0.0],
        "grip = 0.0\nyaw_assist = 0.0\nupright = 0.0",
    );
    let mut run = Run::new(world);
    run.seconds(0.5);
    run.set_input(k, "throttle", f(1.0));
    run.seconds(3.0);
    assert!(
        run.state(k).f32("speed", 0.0) > 15.0,
        "the wheels alone drive it"
    );
    run.set_input(k, "steer", f(1.0));
    run.seconds(1.0);
    assert!(
        run.state(k).f32("yaw_rate", 0.0) < -10.0,
        "and its front wheels steer it"
    );
}

#[test]
fn push_is_applied_once_and_modifiers_return_to_neutral() {
    let mut world = FlintWorld::new();
    ground(&mut world);
    let k = kart(&mut world, "kart", [0.0, 0.0, 0.0], "");
    let mut run = Run::new(world);
    run.seconds(1.0);
    run.set_input(k, "push", toml::Value::Array(vec![f(0.0), f(6.0), f(0.0)]));
    run.set_input(k, "speed_bonus", f(5.0));
    run.frame(1);
    let v = run.world.view(k, VEHICLE_INPUT);
    assert_eq!(
        v.vec3("push", [9.0; 3]),
        [0.0; 3],
        "the push is zeroed once applied"
    );
    assert_eq!(
        v.f32("speed_bonus", 9.0),
        0.0,
        "a modifier is neutral after the frame's steps"
    );
    run.seconds(0.2);
    assert!(run.position(k)[1] > 0.9, "a 6 m/s hop left the ground");
    assert!(!run.state(k).bool("grounded", true), "and is airborne");
    assert!(run.state(k).f32("airborne_time", 0.0) > 0.1);
    run.seconds(2.0);
    assert!(run.state(k).bool("grounded", false), "it lands");
}

/// A hop at speed with the wheel turned right, `air_control` off and on:
/// only with it does the kart turn while its wheels are off the ground,
/// and its travel turns with its nose. The heading's turn, the travel's
/// slip off the nose at the end (degrees), and whether it's still up.
fn heading_turned_in_a_hop(air_control: f64) -> (f32, f32, bool) {
    let mut world = FlintWorld::new();
    ground(&mut world);
    let k = kart(
        &mut world,
        "kart",
        [0.0, 0.0, 0.0],
        &format!(
            "top_speed = 20.0
accel = 16.5
air_control = {air_control}"
        ),
    );
    let mut run = Run::new(world);
    run.seconds(0.5);
    run.set_input(k, "throttle", f(1.0));
    run.seconds(3.0);
    let before = run.state(k).f32("yaw", 0.0);
    run.set_input(k, "push", toml::Value::Array(vec![f(0.0), f(6.0), f(0.0)]));
    run.frame(1);
    run.set_input(k, "steer", f(1.0));
    run.seconds(0.3);
    let airborne = !run.state(k).bool("grounded", true);
    let turned = run.state(k).f32("yaw", 0.0) - before;
    (turned, run.state(k).f32("slip_angle", 0.0), airborne)
}

#[test]
fn air_control_steers_a_hop_and_off_leaves_it_to_its_spin() {
    let (off, _, airborne_off) = heading_turned_in_a_hop(0.0);
    let (on, slip, airborne_on) = heading_turned_in_a_hop(1.0);
    assert!(airborne_off && airborne_on, "both are still in the air");
    assert!(
        slip.abs() < 1.5,
        "the travel turned with the nose, so it lands going where it points: slip {slip} degrees"
    );
    assert!(
        off.abs() < 1.0,
        "with air_control 0 nothing steers off the ground: {off} degrees"
    );
    assert!(
        on < -3.0,
        "air_control 1 turns the hop right (negative yaw): {on} degrees, off {off}"
    );
}

/// The speed over the ground a hop at 20 m/s loses in 0.4 s of flight, at
/// `air_drag`.
fn speed_lost_in_a_hop(air_drag: f64) -> f32 {
    let mut world = FlintWorld::new();
    ground(&mut world);
    let k = kart(
        &mut world,
        "kart",
        [0.0, 0.0, 0.0],
        &format!(
            "top_speed = 20.0
accel = 16.5
air_drag = {air_drag}"
        ),
    );
    let mut run = Run::new(world);
    run.seconds(0.5);
    run.set_input(k, "throttle", f(1.0));
    run.seconds(4.0);
    run.set_input(k, "push", toml::Value::Array(vec![f(0.0), f(6.0), f(0.0)]));
    run.frame(1);
    run.seconds(0.1);
    // Over the ground: the body pitches in flight, so not along its nose
    let flat = |run: &Run| {
        let [x, _, z] = run.state(k).vec3("velocity", [0.0; 3]);
        x.hypot(z)
    };
    let before = flat(&run);
    run.seconds(0.4);
    assert!(!run.state(k).bool("grounded", true), "still in the air");
    before - flat(&run)
}

#[test]
fn air_drag_zero_keeps_a_hops_speed_and_the_default_drags_it() {
    let arcade = speed_lost_in_a_hop(0.0);
    let car = speed_lost_in_a_hop(1.0);
    assert!(
        arcade.abs() < 0.3,
        "air_drag 0: no drag off the ground, lost {arcade} m/s"
    );
    assert!(
        car > 2.0,
        "air_drag 1 (the default) drags in the air too: lost {car} m/s"
    );
}

#[test]
fn vehicle_place_moves_it_there_at_rest() {
    let mut world = FlintWorld::new();
    ground(&mut world);
    let k = kart(&mut world, "kart", [0.0, 0.0, 0.0], "");
    let mut run = Run::new(world);
    run.seconds(0.5);
    run.set_input(k, "throttle", f(1.0));
    run.seconds(2.0);
    run.set_input(k, "throttle", f(0.0));
    assert!(run.vehicles.place(
        &mut run.world,
        &mut run.resources,
        k,
        [10.0, 0.7, 5.0],
        90.0
    ));
    run.seconds(1.0);
    let [x, _, z] = run.position(k);
    assert!(
        (x - 10.0).abs() < 0.3 && (z - 5.0).abs() < 0.3,
        "placed: {x}, {z}"
    );
    let yaw = run.state(k).f32("yaw", 0.0);
    assert!((yaw - 90.0).abs() < 2.0, "facing yaw 90 (-X): {yaw}");
    assert!(run.state(k).f32("speed", 9.0).abs() < 0.5, "at rest");
    // The ground is no vehicle: nothing of it is written
    let ground = run.world.get_id("ground").unwrap();
    let before = run.world.write_stamp(ground);
    assert!(!run
        .vehicles
        .place(&mut run.world, &mut run.resources, ground, [0.0; 3], 0.0));
    assert_eq!(run.world.write_stamp(ground), before);
}

#[test]
fn a_wall_is_a_contact_with_its_normal_entity_and_impact() {
    wall_contact_with_chassis(None);
}

/// A round chassis (FlintKart's puck) meets walls as a box does
#[test]
fn a_cylinder_chassis_sees_the_wall_too() {
    wall_contact_with_chassis(Some(
        "shape = \"cylinder\"\nsize = [2.0, 0.4, 2.0]\nfriction = 0.3",
    ));
}

/// A swept road's wall is a host trimesh (a spline's): a round chassis
/// coasting square into it bounces off within one step, and the contact is
/// still seen (the reach grows with the step's travel)
#[test]
fn a_cylinder_chassis_sees_a_trimesh_wall_it_bounces_off() {
    let mut world = FlintWorld::new();
    ground(&mut world);
    let wall = world.spawn("wall").unwrap();
    put(&mut world, wall, "transform", "position = [0.0, 0.0, 0.0]");
    let k = kart(&mut world, "kart", [0.0, 0.0, 0.0], "");
    put(
        &mut world,
        k,
        "collider",
        "shape = \"cylinder\"\nsize = [2.0, 0.4, 2.0]\nfriction = 0.3\nrestitution = 0.5",
    );
    let mut run = Run::new(world);
    // A 20 m face across the road at z = -30, facing the kart (+Z)
    flint_physics::of_mut(&mut run.resources)
        .expect("physics")
        .register_static_trimesh(
            wall,
            vec![
                [-10.0, 0.0, -30.0],
                [10.0, 0.0, -30.0],
                [10.0, 2.0, -30.0],
                [-10.0, 2.0, -30.0],
            ],
            vec![[0, 1, 2], [0, 2, 3]],
            0.3,
            0.5,
        );
    run.seconds(0.5);
    run.set_input(k, "throttle", f(1.0));
    run.seconds(2.0);
    // Off the throttle: it meets the wall coasting and nothing presses it on
    run.set_input(k, "throttle", f(0.0));
    let mut hit = None;
    for _ in 0..300 {
        run.frame(1);
        if run.state(k).bool("contact", false) {
            hit = Some(run.state(k).f32("impact", 0.0));
            break;
        }
    }
    let impact = hit.expect("drove into the trimesh wall and saw it");
    assert!(impact > 5.0, "hit at speed: {impact} m/s");
    assert_eq!(run.state(k).i64("contact_entity", -1), wall.raw() as i64);
}

fn wall_contact_with_chassis(collider: Option<&str>) {
    let mut world = FlintWorld::new();
    ground(&mut world);
    let wall = world.spawn("wall").unwrap();
    put(
        &mut world,
        wall,
        "transform",
        "position = [0.0, 1.0, -20.0]",
    );
    put(&mut world, wall, "rigidbody", "body_type = \"static\"");
    put(
        &mut world,
        wall,
        "collider",
        "shape = \"box\"\nsize = [20.0, 2.0, 1.0]",
    );
    let k = kart(&mut world, "kart", [0.0, 0.0, 0.0], "");
    if let Some(c) = collider {
        put(&mut world, k, "collider", c);
    }
    let mut run = Run::new(world);
    run.seconds(0.5);
    run.set_input(k, "throttle", f(1.0));
    let mut hit = None;
    for _ in 0..300 {
        run.frame(1);
        if run.state(k).bool("contact", false) {
            hit = Some(run.state(k).f32("impact", 0.0));
            break;
        }
    }
    let impact = hit.expect("drove into the wall");
    assert!(impact > 5.0, "hit at speed: {impact} m/s");
    let s = run.state(k);
    assert_eq!(s.i64("contact_entity", -1), wall.raw() as i64);
    let n = s.vec3("contact_normal", [0.0; 3]);
    assert!(
        n[2] > 0.9,
        "the wall's normal points back at the kart (+Z): {n:?}"
    );
}

/// A round chassis, as FlintKart's is at the nose.
const ROUND: &str = "shape = \"cylinder\"\nsize = [2.0, 0.4, 2.0]\nfriction = 0.3";

/// One shorter than its tyres, whose front wheels swing into a wall the
/// kart turns against.
const SHORT: &str = "shape = \"cylinder\"\nsize = [1.7, 0.4, 1.7]\nfriction = 0.3";

/// A kart driven square into a wall and held there at full throttle, its
/// chassis and tuning as given (#1675). It faces -Z at yaw 0.
fn pinned(chassis: Option<&str>, extra: &str) -> (Run, EntityId) {
    let mut world = FlintWorld::new();
    ground(&mut world);
    let wall = world.spawn("wall").unwrap();
    put(
        &mut world,
        wall,
        "transform",
        "position = [0.0, 1.0, -20.0]",
    );
    put(&mut world, wall, "rigidbody", "body_type = \"static\"");
    put(
        &mut world,
        wall,
        "collider",
        "shape = \"box\"\nsize = [60.0, 2.0, 1.0]",
    );
    let k = kart(&mut world, "kart", [0.0, 0.0, -18.0], extra);
    if let Some(c) = chassis {
        put(&mut world, k, "collider", c);
    }
    let mut run = Run::new(world);
    run.seconds(0.5);
    run.set_input(k, "throttle", f(1.0));
    run.seconds(1.5);
    let s = run.state(k);
    assert!(s.bool("contact", false), "against the wall");
    assert!(s.f32("speed", 9.0).abs() < 0.1, "and stopped by it");
    assert!(s.f32("yaw", 9.0).abs() < 1.0, "square");
    (run, k)
}

#[test]
fn a_vehicle_pinned_square_on_a_wall_stays_there_without_the_pivot_assist() {
    // The documented behaviour of the default, `pivot = 0`: the tyres and
    // the engine hold the nose, and the player reverses off
    for chassis in [None, Some(ROUND)] {
        let (mut run, k) = pinned(chassis, "");
        run.set_input(k, "steer", f(1.0));
        run.seconds(1.0);
        let yaw = run.state(k).f32("yaw", 0.0);
        assert!(yaw.abs() < 10.0, "{chassis:?}: hardly turned: {yaw}");
        run.seconds(1.5);
        let s = run.state(k);
        assert!(s.bool("contact", false), "{chassis:?}: still pinned");
        assert!(
            s.f32("speed", 9.0).abs() < 0.2,
            "{chassis:?}: going nowhere"
        );
    }
}

#[test]
fn the_pivot_assist_turns_a_vehicle_pinned_square_on_a_wall_out_of_it() {
    // #1675: full lock, full throttle, either way. The turn-rate curve asks
    // 55 degrees a second there, and the wheel takes 0.14 s to reach lock,
    // so 41 in the first second is most of what it can be; a box flush on
    // the wall backs off as it turns
    for (chassis, first) in [(None, 28.0), (Some(ROUND), 37.0), (Some(SHORT), 37.0)] {
        for steer in [1.0, -1.0] {
            let (mut run, k) = pinned(chassis, "pivot = 1.0");
            run.set_input(k, "steer", f(steer));
            run.seconds(1.0);
            // Steering right (positive) turns the yaw down
            let turned = -run.state(k).f32("yaw", 0.0) * steer as f32;
            assert!(
                turned > first,
                "{chassis:?} steer {steer}: turned {turned} degrees in a second"
            );
            run.seconds(1.5);
            let speed = run.state(k).f32("speed", 0.0);
            assert!(
                speed > 2.5,
                "{chassis:?} steer {steer}: driving off along it: {speed} m/s"
            );
        }
    }
}

#[test]
fn half_lock_turns_a_pinned_vehicle_out_about_half_as_fast() {
    let (mut run, k) = pinned(Some(ROUND), "pivot = 1.0");
    run.set_input(k, "steer", f(0.5));
    run.seconds(1.0);
    let turned = -run.state(k).f32("yaw", 0.0);
    assert!(
        (15.0..30.0).contains(&turned),
        "turned {turned} degrees in a second"
    );
}

#[test]
fn the_pivot_assist_leaves_everything_else_alone() {
    // To the bit: a vehicle held straight on a wall, a parked one whose
    // wheel is turned, one reversing off the wall with the wheel turned,
    // and one that steers at speed
    let pose = |run: &Run, k: EntityId| {
        let s = run.state(k);
        (run.position(k), s.f32("yaw", 0.0), s.f32("speed", 0.0))
    };
    let pin = |extra: &str, throttle: f64, steer: f64| {
        let (mut run, k) = pinned(Some(ROUND), extra);
        run.set_input(k, "throttle", f(throttle));
        run.set_input(k, "steer", f(steer));
        run.seconds(1.0);
        pose(&run, k)
    };
    for (throttle, steer) in [(1.0, 0.0), (0.0, 1.0), (-1.0, 1.0)] {
        assert_eq!(
            pin("", throttle, steer),
            pin("pivot = 1.0", throttle, steer),
            "throttle {throttle}, steer {steer}"
        );
    }
    let drive = |extra: &str| {
        let mut world = FlintWorld::new();
        ground(&mut world);
        let k = kart(&mut world, "kart", [0.0, 0.0, 0.0], extra);
        let mut run = Run::new(world);
        run.seconds(0.5);
        run.set_input(k, "throttle", f(1.0));
        run.seconds(1.0);
        run.set_input(k, "steer", f(1.0));
        run.seconds(2.0);
        pose(&run, k)
    };
    assert_eq!(drive(""), drive("pivot = 1.0"), "a corner at speed");
}

#[test]
fn the_pivot_assist_pulls_away_at_full_lock_on_open_ground() {
    // The engine eases only against something: nothing here to ease for
    let speed = |extra: &str| {
        let mut world = FlintWorld::new();
        ground(&mut world);
        let k = kart(&mut world, "kart", [0.0, 0.0, 0.0], extra);
        let mut run = Run::new(world);
        run.seconds(0.5);
        run.set_input(k, "throttle", f(1.0));
        run.set_input(k, "steer", f(1.0));
        run.seconds(1.0);
        run.state(k).f32("speed", 0.0)
    };
    let (off, on) = (speed(""), speed("pivot = 1.0"));
    assert!(
        on > 3.0 && (on - off).abs() < 0.15 * off,
        "a full-lock launch: {on} m/s with it, {off} without"
    );
}

#[test]
fn a_vehicle_spawned_mid_run_is_driven_from_its_first_step() {
    let mut world = FlintWorld::new();
    ground(&mut world);
    kart(&mut world, "first", [0.0, 0.0, 0.0], "");
    let mut run = Run::new(world);
    run.seconds(0.5);
    let second = kart(&mut run.world, "second", [5.0, 0.0, 0.0], "");
    run.set_input(second, "throttle", f(1.0));
    run.frame(1);
    assert_eq!(
        run.vehicles.vehicles().len(),
        2,
        "picked up at the next step"
    );
    assert!(
        run.vehicle(second).has_controller(),
        "its body was made by that step's sync-in"
    );
    run.seconds(2.0);
    let v = run.vehicle(second);
    assert!(
        v.wheel_seen.iter().all(|w| w.contact),
        "on its wheels, not on itself"
    );
    assert!(run.state(second).f32("speed", 0.0) > 5.0, "and driving");
}

#[test]
fn the_wheel_children_are_posed_on_their_springs() {
    let mut world = FlintWorld::new();
    ground(&mut world);
    let k = kart(&mut world, "kart", [0.0, 0.0, 0.0], "");
    let mut run = Run::new(world);
    run.seconds(1.0);
    run.set_input(k, "steer", f(1.0));
    run.seconds(0.5);
    let front = run.world.get_id("kart_wheel_0").unwrap();
    let t = run.world.get_transform(front).unwrap();
    assert!((t.position.x + 0.55).abs() < 1e-4 && (t.position.z + 0.75).abs() < 1e-4);
    assert!(
        t.position.y < -0.1 && t.position.y > -0.7,
        "hung on its spring below the attach point: {}",
        t.position.y
    );
    let q = t.rotation_quat.expect("posed by quaternion");
    assert!(
        q[1] < -0.05,
        "the front wheel is steered right (about -Y): {q:?}"
    );
    let back = run.world.get_id("kart_wheel_2").unwrap();
    let qb = run
        .world
        .get_transform(back)
        .unwrap()
        .rotation_quat
        .unwrap();
    assert!(qb[1].abs() < 1e-4, "a back wheel doesn't steer: {qb:?}");
}

#[test]
fn a_player_vehicle_reads_its_actions() {
    let mut world = FlintWorld::new();
    ground(&mut world);
    let k = kart(&mut world, "kart", [0.0, 0.0, 0.0], "");
    world
        .set_field(
            k,
            crate::VEHICLE,
            "driver",
            toml::Value::String("player".into()),
        )
        .unwrap();
    world
        .set_field(k, crate::VEHICLE, "actions", table("throttle = \"go\""))
        .unwrap();
    let mut run = Run::new(world);
    let w = flint_runtime::parse_key_code("KeyW").unwrap();
    run.input.bind_action("go", vec![w]);
    run.input.process_key_down(w);
    run.seconds(2.0);
    assert_eq!(run.world.view(k, VEHICLE_INPUT).f32("throttle", 0.0), 1.0);
    assert!(
        run.state(k).f32("speed", 0.0) > 5.0,
        "the player's key drives it"
    );
}

// --- The chase camera (#1631) ---------------------------------------------

/// A kart with a chase camera, driven by its script input.
fn chased_kart(world: &mut FlintWorld, camera: &str) -> EntityId {
    let k = kart(world, "kart", [0.0, 0.0, 0.0], "top_speed = 24.0");
    put(world, k, crate::CHASE_CAMERA, camera);
    k
}

fn table_vec(v: [f64; 3]) -> toml::Value {
    toml::Value::Array(v.iter().map(|c| f(*c)).collect())
}

#[test]
fn a_chase_camera_sits_behind_and_above_and_looks_ahead() {
    let mut world = FlintWorld::new();
    ground(&mut world);
    let k = chased_kart(&mut world, "");
    let mut run = Run::new(world);
    run.seconds(1.0);
    let eye = run.eye().expect("the chase camera placed the eye");
    let [x, y, z] = run.position(k);
    // The kart faces -Z, so behind it is +Z: FlintKart's 8 m back, 4 m up
    assert!((eye.position.x - x).abs() < 0.01, "{eye:?}");
    assert!(
        (eye.position.z - (z + 8.0)).abs() < 0.05,
        "{eye:?} kart {z}"
    );
    assert!(
        (eye.position.y - (y + 4.0)).abs() < 0.05,
        "{eye:?} kart {y}"
    );
    assert!(
        (eye.target.z - (z - 4.0)).abs() < 0.05,
        "4 m ahead: {eye:?}"
    );
    assert!(
        (eye.fov.unwrap() - 62.0).abs() < 0.01,
        "at rest, 62 degrees"
    );
    let view = run.resources.get::<PlayerView>().unwrap();
    assert_eq!(view.player, Some(k), "the game is played as the kart");
}

/// The camera moves once a step from the pose the step left, so a drive
/// seen at 30, 60 and 144 frames a second ends on one eye, to the bit, and
/// at 144 a frame with no step leaves it where it was.
#[test]
fn a_chase_camera_frames_one_drive_alike_at_30_60_and_144_hz() {
    fn drive(frame_rate: u32) -> (Eye, u64) {
        let mut world = FlintWorld::new();
        ground(&mut world);
        let k = chased_kart(&mut world, "");
        let mut run = Run::new(world);
        run.set_input(k, "throttle", f(1.0));
        run.set_input(k, "steer", f(0.4));
        let mut done = 0u32;
        let mut frame = 0u32;
        while done < 180 {
            frame += 1;
            let due = frame * 60 / frame_rate;
            let steps = due - done;
            let before = run.eye();
            run.frame(steps);
            if steps == 0 && before.is_some() {
                assert_eq!(run.eye(), before, "a frame with no step moves nothing");
            }
            done = due;
        }
        (run.eye().unwrap(), run.vehicles.chase().unwrap().steps)
    }
    let (at30, steps30) = drive(30);
    let (at60, steps60) = drive(60);
    let (at144, steps144) = drive(144);
    assert_eq!((steps30, steps60, steps144), (180, 180, 180));
    assert_eq!(at30, at60);
    assert_eq!(at60, at144);
    // It drove: the camera is well away from the start, and wider with the
    // speed
    assert!(at60.position.z < -10.0, "{at60:?}");
    assert!(at60.fov.unwrap() > 66.0, "{at60:?}");
}

#[test]
fn a_respawn_cuts_and_release_hands_the_shot_back() {
    let mut world = FlintWorld::new();
    ground(&mut world);
    let k = chased_kart(&mut world, "");
    let mut run = Run::new(world);
    run.seconds(0.5);
    let cuts = run.vehicles.chase().unwrap().cuts;
    assert!(run
        .vehicles
        .place(&mut run.world, &mut run.resources, k, [40.0, 0.7, 0.0], 0.0));
    run.seconds(0.1);
    assert_eq!(run.vehicles.chase().unwrap().cuts, cuts + 1, "one cut");
    let eye = run.eye().unwrap();
    assert!(
        (eye.position.x - 40.0).abs() < 0.1,
        "cut, not flown: {eye:?}"
    );

    // A finish camera: the script has the shot, and the modifiers last a frame
    run.world
        .set_field(
            k,
            crate::CHASE_CAMERA,
            "release",
            toml::Value::Boolean(true),
        )
        .unwrap();
    run.world
        .set_field(k, crate::CHASE_CAMERA, "fov_kick", f(9.0))
        .unwrap();
    run.frame(1);
    assert_eq!(run.eye(), None, "released: no eye");
    let cam = run.world.view(k, crate::CHASE_CAMERA);
    assert!(!cam.bool("release", true) && cam.f32("fov_kick", 1.0) == 0.0);
    run.frame(1);
    assert!(run.eye().is_some(), "and back the next frame");
}

#[test]
fn the_modifiers_shape_the_shot_for_a_frame() {
    let mut world = FlintWorld::new();
    ground(&mut world);
    // No lag: the shot is where it wants to be, so the frames compare
    let k = chased_kart(&mut world, "lag = 1000.0");
    let mut run = Run::new(world);
    run.seconds(1.0);
    let plain = run.eye().unwrap();
    run.world
        .set_field(k, crate::CHASE_CAMERA, "shake", table_vec([0.5, 0.25, 0.1]))
        .unwrap();
    run.world
        .set_field(k, crate::CHASE_CAMERA, "fov_kick", f(10.0))
        .unwrap();
    run.frame(0);
    let shaken = run.eye().unwrap();
    // Looking down -Z, the camera's right is +X
    assert!(
        (shaken.position.x - plain.position.x - 0.5).abs() < 1e-4,
        "{shaken:?}"
    );
    assert!((shaken.position.y - plain.position.y - 0.25).abs() < 1e-4);
    assert!((shaken.roll - plain.roll - 0.1).abs() < 1e-6);
    assert!((shaken.fov.unwrap() - plain.fov.unwrap() - 10.0).abs() < 1e-4);
    run.frame(0);
    assert_eq!(run.eye(), Some(plain), "neutral again: the plain shot");
}

/// Where `at` falls on a 1280 x 720 screen seen from `eye` (a pinhole with
/// the eye's vertical field of view, level: these drives never roll it), or
/// `None` behind the eye.
fn on_screen(eye: &Eye, at: flint_core::Vec3) -> Option<[f32; 2]> {
    let sub = |a: flint_core::Vec3, b: flint_core::Vec3| [a.x - b.x, a.y - b.y, a.z - b.z];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let norm = |a: [f32; 3]| {
        let l = dot(a, a).sqrt();
        [a[0] / l, a[1] / l, a[2] / l]
    };
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let fwd = norm(sub(eye.target, eye.position));
    let right = norm(cross(fwd, [0.0, 1.0, 0.0]));
    let up = cross(right, fwd);
    let d = sub(at, eye.position);
    let depth = dot(d, fwd);
    if depth < 0.5 {
        return None;
    }
    let focal = 360.0 / (eye.fov.unwrap_or(60.0).to_radians() * 0.5).tan();
    Some([
        640.0 + focal * dot(d, right) / depth,
        360.0 - focal * dot(d, up) / depth,
    ])
}

/// The median of the frame-to-frame jitter of a screen path: how far each
/// frame's move differs from the frame before's (`|s[k] - 2 s[k-1] +
/// s[k-2]|`), as #1631's probe measured it. A body moving smoothly reads
/// near 0; one moving in 60 Hz steps at 144 Hz frames reads its steps.
fn median_jitter(path: &[[f32; 2]]) -> f32 {
    let mut jitter: Vec<f32> = path
        .windows(3)
        .map(|w| {
            let x = w[2][0] - 2.0 * w[1][0] + w[0][0];
            let y = w[2][1] - 2.0 * w[1][1] + w[0][1];
            (x * x + y * y).sqrt()
        })
        .collect();
    jitter.sort_by(f32::total_cmp);
    jitter[jitter.len() / 2]
}

#[test]
fn at_144_hz_a_rival_passing_the_chase_camera_moves_on_every_frame() {
    /// Three seconds at 1/144 s frames from a real accumulator, the chased
    /// kart at part throttle and a faster rival in the next lane
    /// overtaking it: the rival's and the chased kart's paths on the
    /// screen as drawn (after the first second), and how many frames the
    /// rival didn't move on.
    fn drive(between: bool) -> (Vec<[f32; 2]>, Vec<[f32; 2]>, usize, usize) {
        let mut world = FlintWorld::new();
        ground(&mut world);
        let k = chased_kart(&mut world, "");
        let rival = kart(&mut world, "rival", [3.5, 0.0, 3.0], "top_speed = 40.0");
        // A driven back wheel: its spin, posed by the package
        let wheel = world.get_id("rival_wheel_2").unwrap();
        let mut run = Run::new(world);
        run.set_input(k, "throttle", f(0.6));
        run.set_input(rival, "throttle", f(1.0));
        let frame = 1.0 / 144.0;
        let mut carried = 0.0f64;
        let (mut rival_path, mut kart_path, mut still) = (Vec::new(), Vec::new(), 0);
        let (mut spin, mut spin_still) = (None, 0);
        for i in 0..(3.0 / frame) as u32 {
            carried += frame;
            let steps = (carried / STEP + 1e-9).floor() as u32;
            carried -= steps as f64 * STEP;
            let alpha = between.then_some(carried / STEP);
            run.frame_drawn(steps, alpha);
            if i < 144 {
                continue;
            }
            let turn = run.world.get_transform(wheel).unwrap().rotation_quat;
            if spin.is_some() && spin == turn {
                spin_still += 1;
            }
            spin = turn;
            let eye = run.eye().expect("an eye");
            let drawn = |id| run.world.drawn_position(id).unwrap();
            if let (Some(r), Some(c)) = (on_screen(&eye, drawn(rival)), on_screen(&eye, drawn(k))) {
                if let Some(last) = rival_path.last() {
                    let [lx, ly]: [f32; 2] = *last;
                    if (r[0] - lx).abs() + (r[1] - ly).abs() < 1e-3 {
                        still += 1;
                    }
                }
                rival_path.push(r);
                kart_path.push(c);
            }
        }
        (rival_path, kart_path, still, spin_still)
    }
    let (stepped, stepped_kart, stepped_still, stepped_spin) = drive(false);
    let (drawn, drawn_kart, drawn_still, drawn_spin) = drive(true);
    let (before, after) = (median_jitter(&stepped), median_jitter(&drawn));
    let (kart_before, kart_after) = (median_jitter(&stepped_kart), median_jitter(&drawn_kart));
    eprintln!(
        "rival over {} frames: median jitter {before:.3} px stepped, {after:.3} px drawn \
         between steps; frames it held still {stepped_still} / {drawn_still}; the chased \
         kart {kart_before:.3} / {kart_after:.3} px; frames its wheel didn't turn \
         {stepped_spin} / {drawn_spin}",
        drawn.len()
    );
    assert!(
        stepped_spin > 50,
        "stepped, its wheel turns once a step: {stepped_spin}"
    );
    assert_eq!(
        drawn_spin, 0,
        "posed between steps, its wheel turns on every frame"
    );
    assert!(
        drawn.len() > 200,
        "the rival was in the shot: {} frames",
        drawn.len()
    );
    assert!(
        stepped_still > 50,
        "stepped, it holds still on most frames: {stepped_still}"
    );
    assert_eq!(
        drawn_still, 0,
        "drawn between steps, it moves on every frame"
    );
    assert!(before > 1.0, "stepped, it judders: {before} px");
    assert!(
        after < 0.5,
        "drawn between steps, under half a pixel: {after} px"
    );
    assert!(
        kart_after < 0.5,
        "and the chased kart holds still in the shot: {kart_after} px"
    );
}

/// A 20 m wide trimesh road along -Z from z = 10, a quad a metre, in chunks
/// of 30 m, each its own collider, as a chunked `spline_mesh` is: `grade(d)`
/// is how steeply it falls `d` metres along, degrees. `solid` registers it
/// as the player does a swept road (#1674), else as raw triangles.
fn trimesh_road(run: &mut Run, grade: impl Fn(f32) -> f32, solid: bool) {
    let mut rings = vec![[10.0f32, 0.0f32]];
    let (mut z, mut y) = (10.0f32, 0.0f32);
    for i in 0..240 {
        let (s, c) = grade(i as f32).to_radians().sin_cos();
        z -= c;
        y -= s;
        rings.push([z, y]);
    }
    for (i, chunk) in rings.windows(31).step_by(30).enumerate() {
        let road = run.world.spawn(format!("road_{i}")).unwrap();
        put(
            &mut run.world,
            road,
            "transform",
            "position = [0.0, 0.0, 0.0]",
        );
        let vertices = chunk
            .iter()
            .flat_map(|[z, y]| [[-10.0, *y, *z], [10.0, *y, *z]])
            .collect();
        // Counter-clockwise from above, for a road running along -Z
        let triangles = (0..30u32)
            .flat_map(|s| {
                let b = s * 2;
                [[b, b + 1, b + 2], [b + 1, b + 3, b + 2]]
            })
            .collect();
        let physics = flint_physics::of_mut(&mut run.resources).expect("physics");
        if solid {
            physics.register_static_solid(road, vertices, triangles, 0.8, 0.1);
        } else {
            physics.register_static_trimesh(road, vertices, triangles, 0.8, 0.1);
        }
    }
}

/// A kart driven down a hill of `degrees` whose foot eases onto the flat
/// over `foot` metres: the horizontal speed it brings down, and the least
/// it has on the next 60 m of flat.
fn speed_down_and_after(degrees: f32, foot: f32, solid: bool) -> (f32, f32) {
    let mut world = FlintWorld::new();
    let k = kart(&mut world, "kart", [0.0, 0.0, 0.0], "");
    let mut run = Run::new(world);
    // Flat for 50 m, over the brow by 70, down until 100
    trimesh_road(
        &mut run,
        |d| {
            let brow = ((d - 50.0) / 20.0).clamp(0.0, 1.0);
            let foot = ((d - 100.0) / foot).clamp(0.0, 1.0);
            degrees * brow * (1.0 - foot)
        },
        solid,
    );
    run.seconds(0.5);
    run.set_input(k, "throttle", f(1.0));
    let (mut down, mut after) = (0.0f32, f32::MAX);
    for _ in 0..420 {
        run.frame(1);
        let [x, _, z] = run.state(k).vec3("velocity", [0.0; 3]);
        let speed = x.hypot(z);
        match run.position(k)[2] {
            z if z < -147.0 => break,
            z if z < -87.0 => after = after.min(speed),
            z if z < -75.0 => down = down.max(speed),
            _ => {}
        }
    }
    (down, after)
}

#[test]
fn a_fast_descent_onto_the_flat_keeps_its_speed_on_a_trimesh_road() {
    // The springs press the chassis' nose onto the road at the hill's foot,
    // and that may cost it the friction of it, no more: an arcade kart's
    // height snaps to the road, so it keeps it all (#1674)
    for (degrees, foot, share) in [
        (15.0, 6.0, 0.98),
        (22.0, 6.0, 0.98),
        (22.0, 1.0, 0.93),
        (30.0, 6.0, 0.98),
    ] {
        let (down, after) = speed_down_and_after(degrees, foot, true);
        assert!(down > 24.0, "{degrees} over {foot} m: came down at {down}");
        assert!(
            after > down * share,
            "{degrees} degrees over {foot} m: {down} m/s down, {after} after"
        );
    }
    // What the test is for: on raw triangles the edge between two faces of
    // the flat pushed back along the road, a normal of (-0.05, 0.02, 1.00)
    // off level ground, and stopped it dead (Rapier 0.22)
    let (down, after) = speed_down_and_after(22.0, 6.0, false);
    assert!(
        after < down * 0.2,
        "raw triangles: {down} m/s down, {after} after"
    );
}

#[test]
fn a_wall_of_the_mesh_under_the_wheels_is_still_a_contact() {
    // Ground and wall one collider: what is under the wheels is ground by
    // the way it faces, not by whose collider it is (#1674). It was how a
    // kart hit the apex wall of a banked hairpin unreported: a front
    // wheel's ray had found the wall just before the chassis did.
    let mut world = FlintWorld::new();
    let level = world.spawn("level").unwrap();
    put(&mut world, level, "transform", "position = [0.0, 0.0, 0.0]");
    let k = kart(&mut world, "kart", [0.0, 0.0, 0.0], "");
    let mut run = Run::new(world);
    flint_physics::of_mut(&mut run.resources)
        .expect("physics")
        .register_static_solid(
            level,
            vec![
                // The ground, from z = 10 to the wall's foot at z = -30
                [-20.0, 0.0, 10.0],
                [20.0, 0.0, 10.0],
                [20.0, 0.0, -30.0],
                [-20.0, 0.0, -30.0],
                // The wall's top
                [20.0, 2.0, -30.0],
                [-20.0, 2.0, -30.0],
            ],
            vec![[0, 1, 2], [0, 2, 3], [3, 2, 4], [3, 4, 5]],
            0.8,
            0.1,
        );
    run.seconds(0.5);
    assert!(
        !run.state(k).bool("contact", true),
        "standing on it is no contact"
    );
    run.set_input(k, "throttle", f(1.0));
    let mut hit = None;
    for _ in 0..300 {
        run.frame(1);
        let s = run.state(k);
        if s.bool("contact", false) {
            hit = Some((s.f32("impact", 0.0), s.vec3("contact_normal", [0.0; 3])));
            break;
        }
    }
    let (impact, normal) = hit.expect("drove into the wall and saw it");
    assert!(impact > 5.0, "hit at speed: {impact} m/s");
    assert!(normal[2] > 0.9, "the wall's, towards the kart: {normal:?}");
    assert_eq!(
        run.state(k).i64("contact_entity", -1),
        level.raw() as i64,
        "the mesh the wheels stand on"
    );
}

/// #1667: the chase camera says its vehicle is the player once, so a
/// script's `set_player` after it stands; a vehicle newly chased says so.
#[test]
fn a_player_a_script_names_stands_while_the_chase_camera_runs() {
    let mut world = FlintWorld::new();
    ground(&mut world);
    let k = chased_kart(&mut world, "");
    let driver = world.spawn("driver").unwrap();
    let mut run = Run::new(world);
    run.seconds(0.1);
    let player = |run: &Run| run.resources.get::<PlayerView>().unwrap().player;
    assert_eq!(player(&run), Some(k));

    run.resources.get_mut::<PlayerView>().unwrap().player = Some(driver);
    run.seconds(0.1);
    assert_eq!(player(&run), Some(driver), "the script's word stands");
    assert!(run.eye().is_some(), "and the camera still chases the kart");
}
