// Ribbon trails: each point of a ribbon is stored once (20 bytes, #2366)
// and read by two vertices, one each side, which this stage pushes apart
// across the view, so the ribbon faces the camera wherever it runs. A
// point's age (the frame's `now` less its `birth`) is what fades and
// narrows it.
//
// Each strip is an instance: `strips[instance_index]` names its first and
// last point, its stride and its ribbon's slot. A strip whose points lie
// close together on screen is drawn at every `stride`th point (its first
// and last kept), and `store.rs`'s `TrailDraw::thinned` is the same sum.
//
// A reveal (`set_trail_reveal`) draws the ribbons only up to a game time:
// `birth` goes on to the fragment stage, which drops every fragment laid
// after `reveal.x` and brightens the last `reveal.y` seconds before it, so
// a ribbon is cut where it stood at that time, between two points too,
// with a bright end. `reveal.x` under 0 is no reveal. `Reveal::light` in
// store.rs is the same sum.
//
// The fog and the style mask (#2345): composed after the core's
// `fog_veil.wgsl` and `coverage.wgsl`, this module answers the veils' two
// questions (`coverage_of`, `light_coverage_of`) of its `VertexOutput`, and
// the core's four veil stages draw a ribbon into both veils. So the fog
// reaches a ribbon at its own depth, not at the depth of whatever is
// behind it, and a ribbon in front of a styled entity takes its share of
// the pixel back from the style.

struct TrailCamera {
    view_proj: mat4x4<f32>,
    camera_pos: vec3<f32>,
    now: f32,
    // The view's size in pixels, the projection's vertical scale
    // (1 / tan(fov / 2)), unused
    viewport: vec4<f32>,
    // The game time drawn up to (under 0: everything), the seconds before
    // it that glow, how many times brighter the very end is, unused
    reveal: vec4<f32>,
};

// A ribbon's style: `slots[strip.w]`.
struct TrailSlot {
    color: vec4<f32>,
    color_end: vec4<f32>,
    // width, width_end, lifetime, min_pixels
    shape: vec4<f32>,
    // brightness, unused
    light: vec4<f32>,
};

@group(0) @binding(0) var<uniform> camera: TrailCamera;
// The arena: five words a point (`TrailPoint`): x, y, z, birth, tangent
@group(1) @binding(0) var<storage, read> points: array<u32>;
// A strip: its first point, its last, its stride (low 16 bits) and how far
// past the first the second point drawn is (high 16), its slot
@group(1) @binding(1) var<storage, read> strips: array<vec4<u32>>;
@group(1) @binding(2) var<storage, read> slots: array<TrailSlot>;

// A tangent's three signed 10-bit parts (`pack_tangent`), x lowest. Only
// its direction counts, so it is left unnormalised.
fn unpack_tangent(w: u32) -> vec3<f32> {
    let x = bitcast<i32>(w << 22u) >> 22u;
    let y = bitcast<i32>(w << 12u) >> 22u;
    let z = bitcast<i32>(w << 2u) >> 22u;
    return vec3<f32>(f32(x), f32(y), f32(z));
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    // How far from its middle, metres, and its half width there: what a
    // fragment's place across is the share of (`across_of`). Both are
    // linear over a segment's quad in the world, so their quotient is
    // right where a segment's two ends differ in width (a far ribbon held
    // to `min_pixels`, a tapering one), as one number from -1 to 1 isn't
    @location(1) across: vec2<f32>,
    @location(2) birth: f32,
};

@vertex
fn vs_trail(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) instance: u32,
) -> VertexOutput {
    let strip = strips[instance];
    let slot = slots[strip.w];
    // The pair this vertex is one of, and which side it is
    let pair = vertex >> 1u;
    let side = select(-1.0, 1.0, (vertex & 1u) == 1u);
    var point = strip.x;
    if (pair > 0u) {
        point = min(strip.x + (strip.z >> 16u) + (pair - 1u) * (strip.z & 0xffffu), strip.y);
    }
    let at = point * 5u;
    let position = vec3<f32>(
        bitcast<f32>(points[at]),
        bitcast<f32>(points[at + 1u]),
        bitcast<f32>(points[at + 2u]),
    );
    let birth = bitcast<f32>(points[at + 3u]);
    let tangent = unpack_tangent(points[at + 4u]);

    var out: VertexOutput;
    let age = max(camera.now - birth, 0.0);
    let t = clamp(age / max(slot.shape.z, 1e-4), 0.0, 1.0);

    // Across the ribbon: square to the way it runs and to the eye
    let to_eye = camera.camera_pos - position;
    var across = cross(tangent, to_eye);
    let len = length(across);
    // The tangent's parts run to 511
    if (len > 511e-6) {
        across = across / len;
    } else {
        // Seen end on, or a ribbon of one point: any way across will do
        across = vec3<f32>(0.0, 1.0, 0.0);
    }

    let centre = camera.view_proj * vec4<f32>(position, 1.0);
    // A pixel's size in metres where the point is
    let pixel = max(centre.w, 0.0) * 2.0 / max(camera.viewport.z * camera.viewport.y, 1e-4);
    let width = mix(slot.shape.x, slot.shape.y, t);
    let half = max(width * 0.5, slot.shape.w * 0.5 * pixel);

    let world = position + across * (side * half);
    out.clip_position = camera.view_proj * vec4<f32>(world, 1.0);
    let color = mix(slot.color, slot.color_end, t);
    out.color = vec4<f32>(color.rgb * slot.light.x, color.a);
    out.across = vec2<f32>(side * half, half);
    out.birth = birth;
    return out;
}

// How bright a fragment laid at `birth` is under the reveal: 1, more
// within its glow, or under 0 when it is past the time drawn up to.
fn reveal_light(birth: f32) -> f32 {
    let until = camera.reveal.x;
    if (until < 0.0) {
        return 1.0;
    }
    if (birth > until) {
        return -1.0;
    }
    let span = camera.reveal.y;
    if (span <= 0.0) {
        return 1.0;
    }
    let k = clamp((birth - (until - span)) / span, 0.0, 1.0);
    return 1.0 + (camera.reveal.z - 1.0) * k * k;
}

// Where a fragment is across the ribbon: -1 at one edge, 1 at the other
fn across_of(in: VertexOutput) -> f32 {
    return clamp(in.across.x / max(in.across.y, 1e-9), -1.0, 1.0);
}

// The ribbon's alpha across it: whole down its middle, gone at its edges
fn across_alpha(in: VertexOutput) -> f32 {
    let s = 1.0 - abs(across_of(in));
    return clamp(in.color.a * s * s * (3.0 - 2.0 * s), 0.0, 1.0);
}

// Premultiplied: `additive` adds the colour and keeps what is behind,
// `alpha` covers by the alpha. The ribbon is brightest down its middle and
// gone at its edges.
@fragment
fn fs_trail(in: VertexOutput) -> @location(0) vec4<f32> {
    let glow = reveal_light(in.birth);
    if (glow < 0.0) {
        discard;
    }
    let s = 1.0 - abs(across_of(in));
    let core = s * s * s * s;
    let a = across_alpha(in);
    return vec4<f32>(in.color.rgb * (a * (1.0 + core) * glow), a);
}

// What the veils ask of a ribbon. An `alpha` ribbon hides what is behind
// it by its alpha; nothing past the reveal hides anything.
fn coverage_of(in: VertexOutput) -> f32 {
    if (reveal_light(in.birth) < 0.0) {
        return 0.0;
    }
    return across_alpha(in);
}

// An `additive` ribbon weighs in by the light it adds: its alpha times its
// brightest channel (held to 1), as an additive particle does, so a faint
// thread veils faintly.
fn light_coverage_of(in: VertexOutput) -> f32 {
    if (reveal_light(in.birth) < 0.0) {
        return 0.0;
    }
    let light = max(in.color.r, max(in.color.g, in.color.b));
    return clamp(across_alpha(in) * min(light, 1.0), 0.0, 1.0);
}
