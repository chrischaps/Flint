// The wingman (#2346): a craft a script flies, as an AI would. Each frame
// it picks a station behind the lead's right wing, in the lead's own frame
// (so it climbs into a loop with it), turns toward it with
// `flight_steer_toward`, and sets its throttle by how far ahead the station
// is. The package does the rest at each fixed step: the turn rates, the
// grip, the speed. Its `flight_controller.pilot = "script"` leaves its
// `flight_input` to this script.

const BEHIND = 10.0;   // m behind the lead
const RIGHT = 4.5;     // m off its right wing
const ABOVE = 1.5;     // m above it
const AHEAD = 30.0;    // m: the station is steered at this far down its line
const CATCH = 12.0;    // m ahead or behind that is full throttle, or none

fn on_update() {
    let me = self_entity();
    let lead = get_entity("lead");
    let state = get_component(lead, "flight_state");
    if state == () {
        return;
    }
    let p = get_position(lead);
    let f = state.forward;
    let u = state.up;
    // right = forward x up
    let r = [f[1] * u[2] - f[2] * u[1], f[2] * u[0] - f[0] * u[2], f[0] * u[1] - f[1] * u[0]];
    let station = [
        p.x - f[0] * global::BEHIND + r[0] * global::RIGHT + u[0] * global::ABOVE,
        p.y - f[1] * global::BEHIND + r[1] * global::RIGHT + u[1] * global::ABOVE,
        p.z - f[2] * global::BEHIND + r[2] * global::RIGHT + u[2] * global::ABOVE,
    ];
    // Steer at a point down the lead's line from the station, so the turn
    // lines up with the lead's rather than cutting in on the station
    flight_steer_toward(
        me,
        station[0] + f[0] * global::AHEAD,
        station[1] + f[1] * global::AHEAD,
        station[2] + f[2] * global::AHEAD,
    );
    // How far ahead of us the station is, along the lead's line
    let w = get_position(me);
    let ahead = (station[0] - w.x) * f[0] + (station[1] - w.y) * f[1] + (station[2] - w.z) * f[2];
    let throttle = (ahead / global::CATCH).clamp(-1.0, 1.0);
    set_field(me, "flight_input", "throttle", throttle);
}
