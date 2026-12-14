// Particle shader — GPU-instanced camera-facing quads with per-particle color, size, rotation
// Reads instance data from a storage buffer for efficient rendering of thousands of particles.
// Composed after the core's lighting (`wgsl::LIGHT_AT` and what it needs),
// whose light group is group 2 (#2314).

struct ParticleUniforms {
    view_proj: mat4x4<f32>,
    camera_right: vec3<f32>,
    _pad0: f32,
    camera_up: vec3<f32>,
    _pad1: f32,
};

// Must match flint_particles::ParticleInstance (64 bytes, ADR 0068).
struct ParticleInstance {
    pos_size: vec4<f32>,    // xyz = world position, w = width (size.x)
    color: vec4<f32>,       // rgba tint
    rotation_frame: vec4<f32>, // x = rotation radians, y = frame index, z/w = frames_x/y
    vel_stretch: vec4<f32>, // xyz = velocity * stretch (zero = no stretch), w = height (size.y)
};

// One emitter's draw (#2314), a slot of a buffer bound at a dynamic offset:
// x = `lighting`, how much the scene's light at a particle's centre tints it
// (0 = unlit, as before). Must match `pipeline::DrawParams`.
struct ParticleDrawParams {
    params: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> uniforms: ParticleUniforms;

@group(1) @binding(0)
var<storage, read> instances: array<ParticleInstance>;
@group(1) @binding(1)
var<uniform> draw_params: ParticleDrawParams;

// Group 2 is the core's light group (`light_bindings.wgsl`)

@group(3) @binding(0)
var particle_texture: texture_2d<f32>;
@group(3) @binding(1)
var particle_sampler: sampler;

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_particle(
    @builtin(vertex_index) vertex_index: u32,
    @builtin(instance_index) instance_index: u32,
) -> VertexOutput {
    let inst = instances[instance_index];
    let world_pos = inst.pos_size.xyz;
    let size_x = inst.pos_size.w;
    let size_y = inst.vel_stretch.w;
    let rotation = inst.rotation_frame.x;
    let frame = inst.rotation_frame.y;
    let frames_x = inst.rotation_frame.z;
    let frames_y = inst.rotation_frame.w;

    // Unit quad corners: BL(0), BR(1), TL(2), TR(3)
    var local_x: f32;
    var local_y: f32;
    var u: f32;
    var v: f32;

    switch vertex_index {
        case 0u: {
            local_x = -0.5;
            local_y = -0.5;
            u = 0.0;
            v = 1.0;
        }
        case 1u: {
            local_x = 0.5;
            local_y = -0.5;
            u = 1.0;
            v = 1.0;
        }
        case 2u: {
            local_x = -0.5;
            local_y = 0.5;
            u = 0.0;
            v = 0.0;
        }
        case 3u: {
            local_x = 0.5;
            local_y = 0.5;
            u = 1.0;
            v = 0.0;
        }
        default: {
            local_x = 0.0;
            local_y = 0.0;
            u = 0.0;
            v = 0.0;
        }
    }

    // Apply per-particle rotation around the camera-facing normal
    let cos_r = cos(rotation);
    let sin_r = sin(rotation);
    var rotated_x = local_x * cos_r - local_y * sin_r;
    var rotated_y = local_x * sin_r + local_y * cos_r;

    // Velocity-aligned stretch (rain streaks, spray trails): project the
    // pre-scaled velocity onto the billboard plane and elongate the quad
    // along it. The quad's long axis follows the motion on screen, so
    // falling rain reads as streaks from any camera pitch. Replaces the
    // rotation path (the alignment IS the rotation).
    var stretch_len = 0.0;
    if (dot(inst.vel_stretch.xyz, inst.vel_stretch.xyz) > 1e-12) {
        let v_screen = vec2<f32>(
            dot(inst.vel_stretch.xyz, uniforms.camera_right),
            dot(inst.vel_stretch.xyz, uniforms.camera_up));
        stretch_len = length(v_screen);
        if (stretch_len > 1e-4) {
            let axis = v_screen / stretch_len;             // long axis (screen)
            let perp = vec2<f32>(-axis.y, axis.x);         // short axis
            let along = local_y * (1.0 + stretch_len / max(size_y, 1e-4));
            rotated_x = perp.x * local_x + axis.x * along;
            rotated_y = perp.y * local_x + axis.y * along;
        }
    }

    // Sprite sheet UV calculation
    let fx = max(frames_x, 1.0);
    let fy = max(frames_y, 1.0);
    let frame_i = u32(frame);
    let frame_col = f32(frame_i % u32(fx));
    let frame_row = f32(frame_i / u32(fx));
    let cell_w = 1.0 / fx;
    let cell_h = 1.0 / fy;
    let final_u = (frame_col + u) * cell_w;
    let final_v = (frame_row + v) * cell_h;

    // Billboard in world space
    let world = world_pos
        + uniforms.camera_right * rotated_x * size_x
        + uniforms.camera_up * rotated_y * size_y;

    var out: VertexOutput;
    out.clip_position = uniforms.view_proj * vec4<f32>(world, 1.0);
    out.uv = vec2<f32>(final_u, final_v);
    out.color = inst.color;
    // Lit (#2314): the light arriving at the particle's centre, the same at
    // its four corners, tints its colour by `lighting`; alpha is its own.
    // A perspective camera's clip w is the centre's view depth, which picks
    // the sun's cascade.
    let lighting = draw_params.params.x;
    if (lighting > 0.0) {
        let centre_depth = (uniforms.view_proj * vec4<f32>(world_pos, 1.0)).w;
        let light = light_at(world_pos, centre_depth);
        out.color = vec4<f32>(inst.color.rgb * mix(vec3<f32>(1.0), light, lighting), inst.color.a);
    }
    return out;
}

@fragment
fn fs_particle(in: VertexOutput) -> @location(0) vec4<f32> {
    let tex_color = textureSample(particle_texture, particle_sampler, in.uv);
    return tex_color * in.color;
}

// What each blend mode is handed (#1722). `fs_particle` above is straight
// colour, for alpha and additive. The two below hand their blend states the
// premultiplied colour those states add up.

// Premultiplied: the image is premultiplied (its rgb already times its own
// alpha, so a texel with rgb and no alpha adds light), and the colour is
// straight, so it is premultiplied here: a colour fading its alpha fades its
// light with it. An untextured draw binds the soft disc's premultiplied form.
@fragment
fn fs_particle_premultiplied(in: VertexOutput) -> @location(0) vec4<f32> {
    let tex_color = textureSample(particle_texture, particle_sampler, in.uv);
    return tex_color * vec4<f32>(in.color.rgb * in.color.a, in.color.a);
}

// Multiply: the image and colour are straight, and what's behind goes toward
// itself times the colour by the alpha, dst * mix(1, rgb, a). The blend state
// is src * dst + dst * (1 - a), so src is rgb * a. The colour is held to 1, so
// a multiply never brightens, and alpha 0 leaves the pixel as it was.
@fragment
fn fs_particle_multiply(in: VertexOutput) -> @location(0) vec4<f32> {
    let c = textureSample(particle_texture, particle_sampler, in.uv) * in.color;
    let a = clamp(c.a, 0.0, 1.0);
    return vec4<f32>(clamp(c.rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * a, a);
}

// What the veils ask of a particle (#290, #513): the core's
// `coverage.wgsl` draws both veils from these two answers (`fs_veil`,
// `fs_veil_light`, `fs_fog_veil`, `fs_fog_veil_light`, #1914), so fire in
// front of a styled entity takes its share of the pixel back from the
// style, and the fog weighs it at its own depth, as every mesh's does.

// How much of what's behind it a particle hides: its alpha
fn coverage_of(in: VertexOutput) -> f32 {
    let c = textureSample(particle_texture, particle_sampler, in.uv) * in.color;
    return clamp(c.a, 0.0, 1.0);
}

// An additive particle covers by the light it adds: its alpha times its
// brightest channel (clamped), so a faint ember veils faintly.
fn light_coverage_of(in: VertexOutput) -> f32 {
    let c = textureSample(particle_texture, particle_sampler, in.uv) * in.color;
    let light = max(c.r, max(c.g, c.b));
    return clamp(c.a * min(light, 1.0), 0.0, 1.0);
}
