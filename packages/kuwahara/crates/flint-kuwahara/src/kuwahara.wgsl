// Anisotropic Kuwahara Filter
//
// Uses the blurred structure tensor to orient 8 elliptical sectors along
// local edge directions. Each sector accumulates weighted mean and variance,
// then sectors are blended with low-variance sectors dominating.
// Based on Kyprianidis et al. "Anisotropic Kuwahara Filtering on the GPU"

struct KuwaharaUniforms {
    texel_size: vec2<f32>,
    radius: f32,
    sharpness: f32,
    hardness: f32,
    anisotropy: f32,
    // Which drawing this is (#214). Changes on the wooze field's beat.
    boil_seed: u32,
    // How far the paint moves this frame, as a share of the radius. 0 is off.
    boil: f32,
};

@group(0) @binding(0)
var<uniform> params: KuwaharaUniforms;

@group(1) @binding(0)
var hdr_texture: texture_2d<f32>;
@group(1) @binding(1)
var hdr_sampler: sampler;

@group(2) @binding(0)
var tensor_texture: texture_2d<f32>;
@group(2) @binding(1)
var tensor_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VertexOutput {
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    var out: VertexOutput;
    out.position = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2<f32>(uv.x, 1.0 - uv.y);
    return out;
}

const PI: f32 = 3.14159265359;
const NUM_SECTORS: u32 = 8u;

// Noise features per screen height, for the paint's boil (#214). The same at any
// resolution, and about the size of a brush mark at the default radius.
const BOIL_CELLS: f32 = 18.0;
const BOIL_FINE_CELLS: f32 = 64.0;

// The boil's noise is stylize/noise.wgsl's flint_vnoise (#1256)

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let tx = params.texel_size;
    let radius = i32(params.radius);

    // Boil: each drawing lays the paint down again from a slightly different
    // place, with its strokes turned a little. The offset moves the whole kernel,
    // and the tensor is read through it, so the two tensor passes need no change.
    var uv = in.uv;
    var stroke_turn = 0.0;
    if (params.boil > 0.0) {
        let q = in.uv * vec2<f32>(tx.y / tx.x, 1.0);
        let seed = params.boil_seed;
        let wander = vec2<f32>(
            flint_vnoise(q * BOIL_CELLS, seed) + 0.5 * flint_vnoise(q * BOIL_FINE_CELLS + 17.0, seed),
            flint_vnoise(q * BOIL_CELLS + 41.0, seed) + 0.5 * flint_vnoise(q * BOIL_FINE_CELLS + 73.0, seed),
        ) - 0.75;
        uv = in.uv + wander * 2.0 * params.boil * params.radius * tx;
        stroke_turn = (flint_vnoise(q * BOIL_CELLS + 29.0, seed) - 0.5) * 1.6 * params.boil;
    }

    // Sample blurred structure tensor (explicit LOD — no derivative requirement)
    let tensor = textureSampleLevel(tensor_texture, tensor_sampler, uv, 0.0);
    let E = tensor.r; // Jx*Jx
    let F = tensor.g; // Jx*Jy
    let G = tensor.b; // Jy*Jy

    // Eigenvalue decomposition of 2x2 symmetric matrix [[E,F],[F,G]]
    let disc = sqrt(max((E - G) * (E - G) + 4.0 * F * F, 0.0));
    let lambda1 = 0.5 * (E + G + disc);
    let lambda2 = 0.5 * (E + G - disc);

    // Orientation angle (direction of major eigenvector)
    let phi = 0.5 * atan2(2.0 * F, E - G) + stroke_turn;

    // Anisotropy measure [0,1]
    let A = (lambda1 - lambda2) / max(lambda1 + lambda2, 0.0001);
    let aniso = mix(1.0, 1.0 / max(1.0 - A * params.anisotropy, 0.1), params.anisotropy);

    // Rotation matrix for aligning sectors with edge direction
    let cos_phi = cos(phi);
    let sin_phi = sin(phi);

    // One walk over the window (#1354): each sample inside the ellipse adds into
    // its own sector's slot, so a pixel samples the window once, not once a
    // sector. Each sector still sums the same products in the same order, so the
    // frame is the eight-walk one's byte for byte. The loops end on every input:
    // `radius` is capped at 32 on the CPU (#945), and the arrays and the sector
    // loop are a constant 8.
    var mean: array<vec3<f32>, NUM_SECTORS>;
    var mean_sq: array<vec3<f32>, NUM_SECTORS>;
    var w_sum: array<f32, NUM_SECTORS>;

    let sector_angle = 2.0 * PI / f32(NUM_SECTORS);

    for (var y: i32 = -radius; y <= radius; y = y + 1) {
        for (var x: i32 = -radius; x <= radius; x = x + 1) {
            // Rotate sample position by -phi to align with edge
            let fx = f32(x);
            let fy = f32(y);
            let rx = fx * cos_phi + fy * sin_phi;
            let ry = -fx * sin_phi + fy * cos_phi;

            // Apply anisotropic scaling (stretch along edge direction)
            let sx = rx;
            let sy = ry * aniso;

            // Inside the elliptical radius, the sample goes to its sector
            let dist = sqrt(sx * sx + sy * sy);
            if (dist <= f32(radius)) {
                let sample_angle = atan2(sy, sx) + PI;
                let s = u32(floor(sample_angle / sector_angle)) % NUM_SECTORS;

                // Polynomial weight (Gaussian-like falloff from center)
                let norm_dist = dist / f32(radius);
                let w = pow(1.0 - norm_dist, params.hardness);

                let offset = vec2<f32>(f32(x) * tx.x, f32(y) * tx.y);
                let color = textureSampleLevel(hdr_texture, hdr_sampler, uv + offset, 0.0).rgb;

                mean[s] += color * w;
                mean_sq[s] += color * color * w;
                w_sum[s] += w;
            }
        }
    }

    // Each sector's mean and variance, low-variance sectors dominating
    var total_weight = 0.0;
    var total_color = vec3<f32>(0.0);

    for (var s: u32 = 0u; s < NUM_SECTORS; s = s + 1u) {
        if (w_sum[s] > 0.0) {
            let m = mean[s] / w_sum[s];
            let m2 = mean_sq[s] / w_sum[s];
            let variance = dot(m2 - m * m, vec3<f32>(1.0 / 3.0));
            let sector_weight = exp(-params.sharpness * max(variance, 0.0));
            total_color += m * sector_weight;
            total_weight += sector_weight;
        }
    }

    if (total_weight > 0.0) {
        total_color /= total_weight;
    } else {
        total_color = textureSampleLevel(hdr_texture, hdr_sampler, uv, 0.0).rgb;
    }

    return vec4<f32>(total_color, 1.0);
}
