// crates/flint-render/src/grass_render.wgsl
// Grass instanced rendering: tufts of slim curved blades (#1788)
//
// An instance is a tuft. The blade mesh holds MAX_BLADES blades, each a
// strip of real triangles (nothing is cut away with `discard`), and the
// draw's index count says how many of them a tuft has. Each vertex names
// its blade, its side and how far up the blade it is; everything else (where
// the blade stands in the tuft, which way it leans, how it curves, how the
// wind and a passing foot bend it) is worked out here from the tuft's root,
// so a blade is the same blade every frame.
//
// wooze_noise.wgsl is prepended (grass_pipeline.rs), for the comb of woozy
// grass (#252), and the lights' files (wgsl_sources.rs), local_lights.wgsl
// among them for the lanterns (#1048). Group 0's transform and `clip_of` are
// mesh_vertex.wgsl's (#1244). The scene's water (#2318) reaches the blades
// as it reaches meshes: the sun through `water_sun`, the lanterns through
// `local_lights.wgsl`'s `water_reach`.

struct GrassRenderUniforms {
    wind_direction: vec3<f32>,
    wind_speed: f32,
    wind_strength: f32,
    time: f32,
    bend_radius: f32,
    bend_strength: f32,
    color_base: vec3<f32>,
    blade_width: f32,
    color_tip: vec3<f32>,
    blade_height: f32,
    color_dry: vec3<f32>,
    dry_amount: f32,
    entity_count: u32,
    // Blades in a tuft, and how far from its root they stand (metres)
    blades: f32,
    tuft_radius: f32,
    // 0 parallel sides and a blunt tip, 1 a straight taper to a point
    taper: f32,
    // 0 straight as a spike, 1 upright at the root and curling at the tip
    curve: f32,
    // How far blades lean out from their tuft
    lean: f32,
    // 0 each blade lit on its own face, 1 the field lit as its ground
    soft_shading: f32,
    root_shade: f32,
    translucency: f32,
    gloss: f32,
    // Flat steps of colour and light; 0 shades smoothly
    color_bands: f32,
    // Metres from the camera within which blades cast shadows
    shadow_distance: f32,
    // The frame's camera, the shadow passes' too: a tuft is the same size
    // and shape in a cascade as it is in the view
    camera_pos: vec3<f32>,
    // Metres a pixel covers a metre from the camera
    pixel_size: f32,
    gust_size: f32,
    // How much tufts differ in brightness, 0..1
    tone_variation: f32,
    // Blades of a tuft its shadow draws
    shadow_blades: f32,
    _pad2: f32,
    // Woozy grass (#252): the field's beat, as a shallow-woozy mesh gets it.
    // A swing of 0, as on the wall clock, combs nothing.
    wooze: ShallowWooze,
};

// Woozy grass (#252): how far a blade rooted at `root` leans at its tip. Each
// beat the meadow is combed by the noise shallow wooze moves benches by, read at
// the root so a blade leans whole, and a patch leans together.
fn grass_comb(root: vec3<f32>) -> vec2<f32> {
    let comb = wooze_offset(vec3<f32>(root.x, 0.0, root.z), grass.wooze);
    return comb.xz;
}

// One tuft, as grass_compute.wgsl writes it. `packed`, low byte first: how
// dry it is, how far gone into the distance, and the ground's slope under
// it on x and on z, each a signed byte over SLOPE_RANGE.
struct GrassInstance {
    position: vec3<f32>,
    rotation: f32,
    height: f32,
    width: f32,
    packed: u32,
    // Low byte: its tone, 0 the darkest tuft and 255 the lightest
    extra: u32,
};

const SLOPE_RANGE: f32 = 2.0;

struct EntityPosition {
    position: vec3<f32>,
    _pad: f32,
};

// Bind group 1: Grass render uniforms
@group(1) @binding(0)
var<uniform> grass: GrassRenderUniforms;

// Bind group 2: Lights (light_bindings.wgsl, the scene shaders' own, #738)

// Bind group 3: Instance data + entity positions
@group(3) @binding(0)
var<storage, read> instances: array<GrassInstance>;
@group(3) @binding(1)
var<storage, read> entities: array<EntityPosition>;

// The blade mesh's vertex (`generate_blade_mesh`): `position` is (side,
// height along the blade, blade number), side -1 or 1 on the edges and 0
// at the tip; `uv` is (0 to 1 across, 0 to 1 up).
struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
};

struct VertexOutput {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    // The blade's own face, and the way across it (to round the face)
    @location(2) face_normal: vec3<f32>,
    @location(3) across: vec3<f32>,
    // The ground under the tuft
    @location(4) ground_normal: vec3<f32>,
    // x: how dry, y: how far gone into the distance, z: its tone, all 0..1
    @location(5) tuft: vec3<f32>,
};

// How far round a blade a lantern's light wraps: a blade is lit through as
// much as on its face, so light from low beside it still reaches it (#1048)
const GRASS_LOCAL_WRAP: f32 = 0.5;

// One point or spot light on a blade (#1048): a wrapped diffuse over PI, as
// the ground's Lambert is, so a lantern's pool runs on from the ground into
// the grass at the brightness it has on the ground; and the glow of a tip
// with the lamp behind it, the sun's backlight from the side of the blade
// that faces away from the lamp.
fn grass_local_light(l: LocalLight, N: vec3<f32>, V: vec3<f32>, tip: f32) -> vec3<f32> {
    let wrapped = max((dot(N, l.L) + GRASS_LOCAL_WRAP) / (1.0 + GRASS_LOCAL_WRAP), 0.0);
    let through = pow(max(dot(V, -l.L), 0.0), 4.0) * tip * 0.6 * grass.translucency;
    return (wrapped / PI + through) * l.radiance;
}

fn hash21(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn hash22(p: vec2<f32>) -> vec2<f32> {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * vec3<f32>(0.1031, 0.1030, 0.0973));
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((vec2<f32>(p3.x, p3.x) + vec2<f32>(p3.y, p3.z)) * vec2<f32>(p3.z, p3.y));
}

// Smooth noise in 0..1, a unit from one value to the next
fn value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let w = f * f * (3.0 - 2.0 * f);
    let a = hash21(i);
    let b = hash21(i + vec2<f32>(1.0, 0.0));
    let c = hash21(i + vec2<f32>(0.0, 1.0));
    let d = hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, w.x), mix(c, d, w.x), w.y);
}

// How hard the wind blows at a point on the ground, 0 a lull and 1 the
// middle of a gust: noise carried downwind, so gusts cross the field as
// waves and neighbouring blades lean together.
fn gust_at(ground: vec2<f32>, wind_dir: vec2<f32>) -> f32 {
    let travelled = wind_dir * (grass.time * grass.wind_speed * 2.2);
    let p = (ground - travelled) / grass.gust_size;
    let n = value_noise(p) * 0.65 + value_noise(p * 2.3 + vec2<f32>(5.2, 1.3)) * 0.35;
    return smoothstep(0.22, 0.8, n);
}

// How a blade's width runs from root to tip: a little narrow where it
// leaves the ground, then by `taper` either parallel sides rounding off
// at the tip (0) or a straight run down to a point (1).
fn blade_profile(v: f32) -> f32 {
    let power = mix(7.0, 1.0, pow(clamp(grass.taper, 0.0, 1.0), 0.6));
    let body = 1.0 - pow(v, power);
    let root = mix(0.72, 1.0, smoothstep(0.0, 0.3, v));
    return body * root;
}

// A blade's vertex in the world
struct BladePoint {
    world_pos: vec3<f32>,
    face_normal: vec3<f32>,
    across: vec3<f32>,
    ground_normal: vec3<f32>,
    tuft: vec3<f32>,
};

// Where the blade mesh's vertex lands for the tuft `inst`, drawn as
// `blades` blades each `wider` times its width (a shadow draws fewer,
// wider), and shrunk by `scale` (the shadow pass's reach).
fn blade_point(vertex: VertexInput, inst: GrassInstance, blades: f32, wider: f32, scale: f32) -> BladePoint {
    let side = vertex.position.x;
    let v = vertex.position.y;
    let blade = vertex.position.z;

    let dry = f32(inst.packed & 0xffu) / 255.0;
    let far = f32((inst.packed >> 8u) & 0xffu) / 255.0;
    let slope = (vec2<f32>(
        f32((inst.packed >> 16u) & 0xffu),
        f32((inst.packed >> 24u) & 0xffu),
    ) - 128.0) / 127.0 * SLOPE_RANGE;
    let ground_normal = normalize(vec3<f32>(-slope.x, 1.0, -slope.y));

    var out: BladePoint;
    out.ground_normal = ground_normal;
    out.tuft = vec3<f32>(dry, far, f32(inst.extra & 0xffu) / 255.0);

    if inst.height * scale <= 0.0005 {
        out.world_pos = inst.position;
        out.face_normal = ground_normal;
        out.across = vec3<f32>(1.0, 0.0, 0.0);
        return out;
    }

    // What makes this blade itself, from where its tuft stands
    let seed = inst.position.xz * 7.13 + vec2<f32>(blade * 3.71 + 1.3, blade * 9.17 + 4.1);
    let r = hash22(seed);
    let q = hash22(seed + vec2<f32>(17.7, 3.3));

    // Its root, on a sunflower's spiral round the tuft's, lying on the slope
    let angle = inst.rotation + blade * 2.39996 + (r.x - 0.5) * 1.2;
    // (a far tuft stands for the ones thinned from round it, and spreads
    // over the room they left)
    let room = inverseSqrt(max(1.0 - far, 0.04));
    let reach = grass.tuft_radius * room * sqrt((blade + 0.3 + 0.6 * r.y) / blades);
    let offset = vec2<f32>(cos(angle), sin(angle)) * reach;
    let root = inst.position + vec3<f32>(offset.x, dot(slope, offset), offset.y);

    // It leans out of the tuft, give or take
    let facing = angle + (q.x - 0.5) * 2.4;
    let out_dir = vec2<f32>(cos(facing), sin(facing));
    let height = max(inst.height * scale * (1.0 - 0.4 * q.y), 0.001);

    // Everything that bends it, as how far its tip would go over for each
    // unit of its height: its own lean, the wind, the wooze's comb and
    // whatever walks through
    var bend = out_dir * grass.lean * (0.35 + 0.65 * r.x);

    let wind_dir = normalize(grass.wind_direction.xz + vec2<f32>(0.00001, 0.0));
    let gust = gust_at(root.xz, wind_dir);
    let flutter = sin(grass.time * grass.wind_speed * 3.3 + q.x * 6.28318);
    let blow = grass.wind_strength / max(grass.blade_height, 0.02);
    bend += wind_dir * blow * (0.15 + 0.85 * gust + 0.12 * flutter);
    bend += vec2<f32>(-wind_dir.y, wind_dir.x) * blow * 0.1 * flutter;

    if grass.wooze.leaving.w > 0.0 {
        bend += grass_comb(inst.position) / height;
    }

    for (var i = 0u; i < min(grass.entity_count, 8u); i++) {
        let to_blade = root.xz - entities[i].position.xz;
        let dist = length(to_blade);
        if dist < grass.bend_radius && dist > 0.001 {
            let falloff = pow(1.0 - dist / grass.bend_radius, 2.0);
            bend += normalize(to_blade) * grass.bend_strength * falloff * 1.6;
        }
    }

    // The blade is an arc in the upright plane through `dir`: it leaves
    // the ground tilted by `tilt` and has turned `turn` more by its tip,
    // so it keeps its length however far it is bent
    let amount = length(bend);
    var dir = out_dir;
    if amount > 0.0001 {
        dir = bend / amount;
    }
    let over = min(amount * 1.35, 1.45);
    let curve = clamp(grass.curve, 0.0, 1.0);
    let tilt = over * (1.0 - curve);
    let turn = over * curve * 2.0;
    let angle_here = tilt + turn * v;
    var along: f32;
    var up: f32;
    if turn > 0.001 {
        along = (cos(tilt) - cos(angle_here)) / turn;
        up = (sin(angle_here) - sin(tilt)) / turn;
    } else {
        along = v * sin(tilt);
        up = v * cos(tilt);
    }
    let dir3 = vec3<f32>(dir.x, 0.0, dir.y);
    let spine = root + (dir3 * along + vec3<f32>(0.0, up, 0.0)) * height;

    // Its width lies across the lean, turned a little to face the camera
    // so a blade seen edge-on is still there
    var across = vec3<f32>(-dir.y, 0.0, dir.x);
    let to_camera = grass.camera_pos - root;
    let view_flat = normalize(to_camera.xz + vec2<f32>(0.00001, 0.0));
    var sideways = vec3<f32>(-view_flat.y, 0.0, view_flat.x);
    if dot(sideways, across) < 0.0 {
        sideways = -sideways;
    }
    across = normalize(mix(across, sideways, 0.3));

    // Never narrower than a pixel or so: a blade thinner than that
    // flickers in and out of the picture as noise
    let distance_to_camera = length(to_camera);
    var half_width = 0.5 * grass.blade_width * inst.width * (0.75 + 0.5 * r.y) * wider;
    half_width = max(half_width, 0.6 * grass.pixel_size * distance_to_camera);

    out.world_pos = spine + across * (side * half_width * blade_profile(v));
    // The face that looks up and back along the lean
    out.face_normal = vec3<f32>(0.0, sin(angle_here), 0.0) - dir3 * cos(angle_here);
    out.across = across;
    return out;
}

@vertex
fn vs_main(
    vertex: VertexInput,
    @builtin(instance_index) instance_idx: u32,
) -> VertexOutput {
    let point = blade_point(vertex, instances[instance_idx], max(grass.blades, 1.0), 1.0, 1.0);

    var out: VertexOutput;
    out.clip_pos = clip_of(vec4<f32>(point.world_pos, 1.0));
    out.world_pos = point.world_pos;
    out.uv = vertex.uv;
    out.face_normal = point.face_normal;
    out.across = point.across;
    out.ground_normal = point.ground_normal;
    out.tuft = point.tuft;
    return out;
}

// `x` in `steps` flat steps, or as it is when `steps` is 0
fn banded(x: f32, steps: f32) -> f32 {
    if steps < 1.0 {
        return x;
    }
    return clamp((floor(x * steps) + 0.5) / steps, 0.0, 1.0);
}

@fragment
fn fs_main(in: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let height = in.uv.y;
    let dry = in.tuft.x;
    let far = in.tuft.y;
    let bands = grass.color_bands;

    let view_dir = normalize(grass.camera_pos - in.world_pos);
    let ground = normalize(in.ground_normal);

    // The blade's face, rounded from edge to edge as a real one is
    // folded along its spine, and turned to whoever is looking
    var face = normalize(normalize(in.face_normal) + normalize(in.across) * ((in.uv.x - 0.5) * 1.1));
    if dot(face, view_dir) < 0.0 {
        face = -face;
    }
    // Far off a blade is a few pixels: lit on its own face it glitters,
    // so the distance shades the field as its ground whatever the style
    let soft = max(clamp(grass.soft_shading, 0.0, 1.0), smoothstep(0.15, 0.75, far));
    let normal = normalize(mix(face, ground, soft));

    // Root to tip, the dry tint laid over it where the tuft is dry
    let rise = banded(height, bands);
    var color = mix(grass.color_base, grass.color_tip, rise);
    let dryness = clamp(dry * grass.dry_amount * 2.0, 0.0, 1.0) * mix(1.0, 0.6, far);
    color = mix(color, grass.color_dry * mix(0.75, 1.0, rise), dryness);
    // No two tufts are quite the same green; far off the difference is
    // the patches', and the blade-by-blade part of it fades
    color *= 1.0 + (in.tuft.z - 0.5) * 1.2 * clamp(grass.tone_variation, 0.0, 1.0) * mix(1.0, 0.7, far);

    // Down among the roots less light of any kind gets in
    let open = mix(1.0 - clamp(grass.root_shade, 0.0, 1.0), 1.0, smoothstep(0.0, 0.75, rise));

    // The point and spot lights (#1048). With none, both loops run zero
    // times and `lamps` adds nothing to the sums below.
    var lamps = vec3<f32>(0.0);
    for (var i = 0u; i < lights.point_count; i = i + 1u) {
        lamps += grass_local_light(point_light_at(i, in.world_pos, normal, in.clip_pos.xy),
            normal, view_dir, height);
    }
    for (var i = 0u; i < lights.spot_count; i = i + 1u) {
        lamps += grass_local_light(spot_light_at(i, in.world_pos, normal, in.clip_pos.xy),
            normal, view_dir, height);
    }

    // The sky lights the field from above and the ground from below
    let ambient = mix(lights.ambient_ground.rgb, lights.ambient_sky.rgb, 0.5 + 0.5 * normal.y);
    var lit = (ambient + lamps) * open;
    var sheen = vec3<f32>(0.0);

    if lights.directional_count > 0u {
        let sun = lights.directional_lights[0];
        // `direction` points toward the light (#1387)
        let light_dir = normalize(sun.direction);
        let view_depth = length(grass.camera_pos - in.world_pos);
        let shadow = shadow_factor(in.world_pos, view_depth, ground);

        // The sun on the face, wrapped: a blade is thin and lit through
        let wrap = 0.45;
        let facing = clamp((dot(normal, light_dir) + wrap) / (1.0 + wrap), 0.0, 1.0);
        let diffuse = banded(facing, bands);

        // With the sun behind it a blade glows, most at its thin tip
        let behind = pow(max(dot(view_dir, -light_dir), 0.0), 3.0);
        let through = behind * (0.25 + 0.75 * height) * grass.translucency * 0.9;

        // And where a face throws the sun at the eye, a sheen
        let half_way = normalize(light_dir + view_dir);
        let glint = pow(max(dot(face, half_way), 0.0), 40.0) * grass.gloss * (1.0 - soft) * height;

        // Over PI, as the ground's Lambert is: the field is as bright as
        // the ground it grows from. Under the scene's water, what the
        // water above left of the sun and its caustics, as on the ground
        // (#2318; exactly 1 dry)
        let sunlight = sun.color * water_sun(in.world_pos, light_dir, shadow)
            * (sun.intensity * shadow / PI);
        lit += sunlight * (diffuse + through) * mix(open, 1.0, 0.4);
        sheen = sunlight * glint * 1.5;
    }

    return vec4<f32>(color * lit + sheen, 1.0);
}

// Shadow pass vertex shader: the same tufts out to `shadow_distance` from
// the frame's camera, shrinking away over the last of it so no shadow pops.
// A field costs what its triangles cost, so a shadow is drawn from an index
// buffer of its own: every other blade of the tuft, as the one triangle from
// its root to its tip, each wider by the blades left out and by what a
// straight taper loses of a blade's own outline.
@vertex
fn vs_shadow(
    vertex: VertexInput,
    @builtin(instance_index) instance_idx: u32,
) -> @builtin(position) vec4<f32> {
    let inst = instances[instance_idx];
    let reach = grass.shadow_distance;
    let away = distance(inst.position, grass.camera_pos);
    var scale = 0.0;
    if reach > 0.0 {
        scale = 1.0 - smoothstep(reach * 0.75, reach, away);
    }
    let casting = max(grass.shadow_blades, 1.0);
    let point = blade_point(vertex, inst, casting, max(grass.blades, 1.0) / casting * 1.4, scale);

    // Shadow uses transform.view_proj which will be set to the shadow cascade VP
    return clip_of(vec4<f32>(point.world_pos, 1.0));
}
