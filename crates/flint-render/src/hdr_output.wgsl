// HDR output (#1356): the window's last pass when it presents HDR.
//
// Reads the stage (linear, 1.0 = SDR white, highlights above it) and the
// HUD overlay (egui's gamma-encoded, premultiplied colour over transparent),
// lays the HUD over the scene in display space as egui blends over an SDR
// frame, so the HUD sits at SDR reference white, then encodes for the
// swapchain's color space. Values follow wgpu 30's HDR surface example.

struct OutputUniforms {
    // 0 scRGB (linear, 1.0 = 80 nits), 1 PQ (BT.2020), 2 extended sRGB
    mode: u32,
    // scRGB: units per SDR white; PQ: nits of SDR white; extended sRGB: 1
    scale: f32,
    _pad0: f32,
    _pad1: f32,
};

@group(0) @binding(0) var<uniform> out_params: OutputUniforms;
@group(0) @binding(1) var stage: texture_2d<f32>;
@group(0) @binding(2) var overlay: texture_2d<f32>;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
};

@vertex
fn vs_output(@builtin(vertex_index) i: u32) -> VertexOut {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var out: VertexOut;
    out.position = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
    return out;
}

// The sRGB curve continued past [0, 1] with odd symmetry, so a highlight
// above SDR white is encoded rather than clipped.
fn srgb_encode_ext(c: vec3<f32>) -> vec3<f32> {
    let a = abs(c);
    let lo = a * 12.92;
    let hi = 1.055 * pow(a, vec3<f32>(1.0 / 2.4)) - 0.055;
    return sign(c) * select(hi, lo, a <= vec3<f32>(0.0031308));
}

fn srgb_decode_ext(c: vec3<f32>) -> vec3<f32> {
    let a = abs(c);
    let lo = a / 12.92;
    let hi = pow((a + 0.055) / 1.055, vec3<f32>(2.4));
    return sign(c) * select(hi, lo, a <= vec3<f32>(0.04045));
}

// SMPTE ST 2084 (PQ); y is luminance over 10,000 nits.
fn pq_encode(y: vec3<f32>) -> vec3<f32> {
    let m1 = 0.1593017578125;
    let m2 = 78.84375;
    let c1 = 0.8359375;
    let c2 = 18.8515625;
    let c3 = 18.6875;
    let yp = pow(max(y, vec3<f32>(0.0)), vec3<f32>(m1));
    return pow((c1 + c2 * yp) / (1.0 + c3 * yp), vec3<f32>(m2));
}

// Linear BT.709 to linear BT.2020, both D65 (column-major).
const BT709_TO_BT2020 = mat3x3<f32>(
    vec3<f32>(0.627402, 0.069095, 0.016394),
    vec3<f32>(0.329292, 0.919544, 0.088028),
    vec3<f32>(0.043306, 0.011360, 0.895578),
);

@fragment
fn fs_output(in: VertexOut) -> @location(0) vec4<f32> {
    let texel = vec2<i32>(in.position.xy);
    var color = textureLoad(stage, texel, 0).rgb;
    let hud = textureLoad(overlay, texel, 0);
    // Where the HUD drew nothing the scene passes untouched, HDR and all
    if (hud.a > 0.0 || any(hud.rgb > vec3<f32>(0.0))) {
        let shown = hud.rgb + (1.0 - hud.a) * srgb_encode_ext(color);
        color = srgb_decode_ext(shown);
    }
    var out: vec3<f32>;
    switch out_params.mode {
        case 1u: {
            out = pq_encode(BT709_TO_BT2020 * (color * out_params.scale / 10000.0));
        }
        case 2u: {
            out = srgb_encode_ext(color);
        }
        default: {
            out = color * out_params.scale;
        }
    }
    return vec4<f32>(out, 1.0);
}
