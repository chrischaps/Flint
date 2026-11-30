// Auto exposure (#1891): the light adapts as eyes do.
//
// Two compute entry points over one layout, recorded between the HDR
// stage and the composite in the frame's one encoder, so the composite
// reads this frame's adapted exposure and the CPU never waits on it:
//
//   cs_histogram  every texel of the scene's HDR picture into a histogram
//                 of log2 luminance, weighted toward the centre. Integer
//                 atomics, so the counts are the same in any order.
//   cs_adapt      one thread: meters the histogram (the mean of the middle
//                 of it, and the brightest few percent held under the
//                 ceiling) and steps the adapted EV toward it.
//
// `metered` in auto_exposure.rs is this file's CPU mirror: change both.

const BINS: u32 = 128u;
// Bin 0 holds black (at or under 2^LOG_MIN); bins 1..BINS-1 split
// LOG_MIN..LOG_MAX evenly, 20 stops in 127 steps of 0.157 EV.
const LOG_MIN: f32 = -12.0;
const LOG_MAX: f32 = 8.0;
// The centre weighting's integer scale: a texel counts 0..=64 times.
const WEIGHT_SCALE: f32 = 64.0;
// The mean is taken between these shares of the weighted histogram, so
// the darkest and brightest tenth (a black trunk, the sun's disc) can't
// pull it.
const LOW_SHARE: f32 = 0.10;
const HIGH_SHARE: f32 = 0.90;
// The highlight guard: the texel at this share (all but the brightest 2%)
// is held at or under CEILING after exposure, where the tonemap is at 95%
// of white. That is what keeps sunlit snow from clipping, whatever the
// mean asks for.
const GUARD_SHARE: f32 = 0.98;
const CEILING: f32 = 3.0;
// Middle grey: the mean is put here, times the compensation.
const KEY: f32 = 0.18;

struct ExposureParams {
    ev_min: f32,
    ev_max: f32,
    speed_brighten: f32,
    speed_darken: f32,
    center_weight: f32,
    dt: f32,
    // 1: settle at once (the first frame, a new scene, auto exposure just
    // switched on)
    snap: f32,
    // log2 of `exposure`, the compensation on the key
    compensation_ev: f32,
    size: vec2<u32>,
    _pad: vec2<u32>,
};

// What the composite reads (`exposure_state` there)
struct ExposureState {
    ev: f32,
    scale: f32,
    primed: f32,
    target_ev: f32,
};

@group(0) @binding(0) var<uniform> params: ExposureParams;
@group(0) @binding(1) var<storage, read_write> histogram: array<atomic<u32>, 128>;
@group(0) @binding(2) var<storage, read_write> state: ExposureState;
@group(0) @binding(3) var scene: texture_2d<f32>;

var<workgroup> local_bins: array<atomic<u32>, 128>;

// BINS for a texel to leave out (NaN, infinity)
fn bin_of(lum: f32) -> u32 {
    if (!(lum < 3.0e38)) {
        return BINS;
    }
    if (!(lum > exp2(LOG_MIN))) {
        return 0u;
    }
    let t = (log2(lum) - LOG_MIN) / (LOG_MAX - LOG_MIN);
    return 1u + min(u32(max(t, 0.0) * f32(BINS - 1u)), BINS - 2u);
}

fn metering_weight(p: vec2<u32>) -> u32 {
    let uv = (vec2<f32>(p) + 0.5) / vec2<f32>(params.size);
    // 0 at the centre, 1 in a corner
    let r = length((uv - 0.5) * 2.0) * 0.70710678;
    let w = 1.0 - clamp(params.center_weight, 0.0, 1.0) * smoothstep(0.0, 1.0, r);
    return u32(w * WEIGHT_SCALE + 0.5);
}

@compute @workgroup_size(16, 16)
fn cs_histogram(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(local_invocation_index) li: u32,
) {
    if (li < BINS) {
        atomicStore(&local_bins[li], 0u);
    }
    workgroupBarrier();
    if (gid.x < params.size.x && gid.y < params.size.y) {
        let c = textureLoad(scene, vec2<i32>(gid.xy), 0).rgb;
        let lum = dot(max(c, vec3<f32>(0.0)), vec3<f32>(0.2126, 0.7152, 0.0722));
        let bin = bin_of(lum);
        let w = metering_weight(gid.xy);
        if (bin < BINS && w > 0u) {
            atomicAdd(&local_bins[bin], w);
        }
    }
    workgroupBarrier();
    if (li < BINS) {
        let n = atomicLoad(&local_bins[li]);
        if (n > 0u) {
            atomicAdd(&histogram[li], n);
        }
    }
}

const BIN_WIDTH: f32 = (LOG_MAX - LOG_MIN) / f32(BINS - 1u);

// The log2 luminance a bin starts at; bin 0 is all LOG_MIN
fn bin_floor(b: u32) -> f32 {
    if (b == 0u) {
        return LOG_MIN;
    }
    return LOG_MIN + f32(b - 1u) * BIN_WIDTH;
}

fn bin_centre(b: u32) -> f32 {
    if (b == 0u) {
        return LOG_MIN;
    }
    return bin_floor(b) + 0.5 * BIN_WIDTH;
}

@compute @workgroup_size(1)
fn cs_adapt() {
    var total = 0u;
    for (var b = 0u; b < BINS; b = b + 1u) {
        total = total + atomicLoad(&histogram[b]);
    }
    let lo_ev = min(params.ev_min, params.ev_max);
    let hi_ev = max(params.ev_min, params.ev_max);
    var target_ev = clamp(params.compensation_ev, lo_ev, hi_ev);
    if (total > 0u) {
        let all = f32(total);
        let low = all * LOW_SHARE;
        let high = all * HIGH_SHARE;
        let guard = all * GUARD_SHARE;
        var below = 0.0;
        var sum_w = 0.0;
        var sum_log = 0.0;
        var guard_log = LOG_MAX;
        var guarded = false;
        for (var b = 0u; b < BINS; b = b + 1u) {
            let n = f32(atomicLoad(&histogram[b]));
            let a = max(below, low);
            let z = min(below + n, high);
            if (z > a) {
                sum_w = sum_w + (z - a);
                sum_log = sum_log + (z - a) * bin_centre(b);
            }
            if (!guarded && n > 0.0 && below + n >= guard) {
                // Where in the bin the guard's share falls, so the guard
                // moves smoothly as texels cross into the bin
                var into = 0.0;
                if (b > 0u) {
                    into = clamp((guard - below) / n, 0.0, 1.0) * BIN_WIDTH;
                }
                guard_log = bin_floor(b) + into;
                guarded = true;
            }
            below = below + n;
        }
        let mean_log = sum_log / max(sum_w, 1e-6);
        let key_ev = log2(KEY) - mean_log + params.compensation_ev;
        let guard_ev = log2(CEILING) - guard_log;
        target_ev = clamp(min(key_ev, guard_ev), lo_ev, hi_ev);
    }
    var ev = state.ev;
    if (state.primed < 0.5 || params.snap > 0.5) {
        ev = target_ev;
    } else {
        var speed = params.speed_darken;
        if (target_ev > ev) {
            speed = params.speed_brighten;
        }
        let k = 1.0 - exp(-max(params.dt, 0.0) * max(speed, 0.0));
        ev = ev + (target_ev - ev) * k;
    }
    state.ev = ev;
    state.scale = exp2(ev);
    state.primed = 1.0;
    state.target_ev = target_ev;
}
