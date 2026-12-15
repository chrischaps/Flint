// Procedural sky shader — gradient + sun disc + hash stars + FBM clouds, and
// a sky seen from space: stars all round, nebulae, a galaxy's band, a planet.
//
// Replaces the static equirect skybox when a `sky` component is present.
// Everything is driven by a SkyUniforms block that a time-of-day controller
// (game script) interpolates each frame; there are no discrete sky states,
// so dawn blends into noon into dusk into starfield with no pops.
//
// The sun disc direction/color are copied CPU-side from the scene's first
// directional light — the drawn sun and the lighting can never disagree.

struct SkyUniforms {
    inv_view_proj: mat4x4<f32>,     // rotation-only inverse view-projection
    sun_dir: vec3<f32>,             // TOWARD the sun (light convention)
    sun_disc_size: f32,             // angular radius in radians
    sun_color: vec4<f32>,           // rgb * intensity (linear HDR)
    zenith_color: vec4<f32>,
    horizon_color: vec4<f32>,
    haze_color: vec4<f32>,          // thin band hugging the horizon
    cloud_tint: vec4<f32>,
    sun_glow: f32,                  // glow strength around the disc
    star_opacity: f32,              // 0 day … 1 night
    cloud_coverage: f32,            // 0 clear … 1 overcast
    cloud_density: f32,             // edge softness / thickness
    cloud_scale: f32,               // world-ish frequency of cloud noise
    cloud_drift_x: f32,
    cloud_drift_y: f32,
    time: f32,
    // ── A sky seen from space (all off by default: a zero in the switch of
    // each leaves the frame as it was) ──
    star_params: vec4<f32>,         // x stars all round (0/1), y cell threshold, z core radius, w twinkle
    star_tint: vec4<f32>,           // x how far stars take a temperature's colour
    nebula_color: vec4<f32>,        // rgb, a = strength (0 none)
    nebula_color_b: vec4<f32>,      // rgb, a = noise scale
    nebula_offset: vec4<f32>,       // xyz where in the noise the sky sits
    galaxy_color: vec4<f32>,        // rgb, a = strength (0 none)
    galaxy_axis: vec4<f32>,         // xyz the band's pole (unit), w its width
    planet_dir: vec4<f32>,          // xyz toward the planet (unit), w angular radius (0 none)
    planet_axis: vec4<f32>,         // xyz its pole (unit), w bands pole to pole
    planet_color: vec4<f32>,
    planet_band_color: vec4<f32>,   // rgb, a = how far the bands take it
    planet_atmosphere: vec4<f32>,   // rgb, a = strength
    planet_ring_color: vec4<f32>,   // rgb, a = opacity (0 none)
    planet_ring: vec4<f32>,         // x inner, y outer radius, in planet radii
};

@group(0) @binding(0) var<uniform> sky: SkyUniforms;

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) ray_dir: vec3<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) vid: u32) -> VsOut {
    let x = f32(i32(vid & 1u) * 4 - 1);
    let y = f32(i32(vid >> 1u) * 4 - 1);
    let clip = vec4<f32>(x, y, 1.0, 1.0);
    let world = sky.inv_view_proj * clip;

    var out: VsOut;
    out.position = vec4<f32>(x, y, 1.0, 1.0);   // far plane
    out.ray_dir = world.xyz / world.w;
    return out;
}

// ── Noise ───────────────────────────────────────────────────────────────

// Sinless hashes (Hoskins): GPU sin() is only accurate near the origin, and
// fbm octaves + cloud drift push lattice coords far past that — the old
// fract(sin(...)) hash degenerated into blocky lattice artifacts.
fn hash2(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn hash3(p: vec3<f32>) -> f32 {
    var p3 = fract(p * 0.1031);
    p3 += dot(p3, p3.zyx + 31.32);
    return fract((p3.x + p3.y + p3.z) * p3.z);
}

fn value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash2(i);
    let b = hash2(i + vec2<f32>(1.0, 0.0));
    let c = hash2(i + vec2<f32>(0.0, 1.0));
    let d = hash2(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn fbm(p: vec2<f32>) -> f32 {
    var v = 0.0;
    var a = 0.5;
    var q = p;
    for (var i = 0; i < 4; i = i + 1) {
        v += a * value_noise(q);
        q = q * 2.11 + vec2<f32>(13.7, 5.3);
        a *= 0.5;
    }
    return v;
}

// ── Space: stars all round, nebulae, a galaxy's band, a planet ───────────

// A lattice corner's value, hashed from its integer coordinates (PCG3D,
// Jarzynski and Olano 2020). The float hash3 above reads `corner * 0.1031`,
// and a compiler may round that once for one cell and twice for its
// neighbour (`i * 0.1031 + 0.1031`): one ulp in, up to 0.09 out at the
// higher octaves, and the noise steps at every lattice face, a seam the
// nebula's warp draws as a hairline (#2344). Integers are exact from every
// side.
fn hash3i(c: vec3<i32>) -> f32 {
    var v = bitcast<vec3<u32>>(c) * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v = v ^ (v >> vec3<u32>(16u));
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return f32(v.x >> 8u) * (1.0 / 16777216.0);
}

// 3D value noise on the view direction: seamless over the whole sphere,
// with no pole to pinch at.
fn value_noise3(p: vec3<f32>) -> f32 {
    let i = vec3<i32>(floor(p));
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let x00 = mix(hash3i(i), hash3i(i + vec3<i32>(1, 0, 0)), u.x);
    let x10 = mix(hash3i(i + vec3<i32>(0, 1, 0)), hash3i(i + vec3<i32>(1, 1, 0)), u.x);
    let x01 = mix(hash3i(i + vec3<i32>(0, 0, 1)), hash3i(i + vec3<i32>(1, 0, 1)), u.x);
    let x11 = mix(hash3i(i + vec3<i32>(0, 1, 1)), hash3i(i + vec3<i32>(1, 1, 1)), u.x);
    return mix(mix(x00, x10, u.y), mix(x01, x11, u.y), u.z);
}

fn fbm3(p: vec3<f32>) -> f32 {
    var v = 0.0;
    var a = 0.5;
    var q = p;
    for (var i = 0; i < 5; i = i + 1) {
        v += a * value_noise3(q);
        q = q * 2.03 + vec3<f32>(13.7, 5.3, 8.9);
        a *= 0.5;
    }
    return v;
}

// A star's colour by temperature: blue-white through white and gold to a
// cool red, the hot ones the fewest.
fn star_temperature(t: f32) -> vec3<f32> {
    let hot = vec3<f32>(0.68, 0.80, 1.0);
    let white = vec3<f32>(1.0, 0.98, 0.94);
    let gold = vec3<f32>(1.0, 0.84, 0.58);
    let cool = vec3<f32>(1.0, 0.58, 0.42);
    if (t < 0.18) {
        return mix(hot, white, t / 0.18);
    } else if (t < 0.62) {
        return white;
    } else if (t < 0.88) {
        return mix(white, gold, (t - 0.62) / 0.26);
    }
    return mix(gold, cool, (t - 0.88) / 0.12);
}

// One layer of stars over the whole sphere: a hash a lattice cell, a star in
// the cells over `threshold`, kept inside its cell so no neighbour clips it.
// Brightness falls off steeply (many faint, few bright), and the brightest
// run past 1 for the bloom to find.
fn star_layer(dir: vec3<f32>, grid: f32, threshold: f32, radius: f32, salt: f32) -> vec3<f32> {
    let cell = floor(dir * grid);
    let h = hash3(cell + salt);
    if (h <= threshold) {
        return vec3<f32>(0.0);
    }
    let jitter = vec3<f32>(hash3(cell + 1.7 + salt), hash3(cell + 4.2 + salt), hash3(cell + 9.1 + salt));
    let star_pos = (cell + 0.22 + 0.56 * jitter) / grid;
    let d = length(normalize(star_pos) - dir);
    let core = 1.0 - smoothstep(0.0, radius, d);
    let rank = fract(h * 91.7);
    let brightness = 0.12 + 2.4 * rank * rank * rank * rank;
    var twinkle = 1.0;
    if (sky.star_params.w > 0.0) {
        twinkle = mix(1.0, 0.7 + 0.3 * sin(sky.time * 2.5 + h * 40.0), sky.star_params.w);
    }
    let tint = mix(vec3<f32>(1.0, 0.98, 0.92), star_temperature(fract(h * 517.3)), sky.star_tint.x);
    return tint * (core * core * brightness * twinkle);
}

// How strongly a direction lies in the galaxy's band: 1 on its plane.
fn galaxy_band(dir: vec3<f32>) -> f32 {
    let lat = dot(dir, sky.galaxy_axis.xyz);
    let w = max(sky.galaxy_axis.w, 0.01);
    return exp(-(lat * lat) / (w * w));
}

// Wisps of two colours with dark lanes through them, domain-warped so they
// curl instead of clumping.
fn nebula(dir: vec3<f32>) -> vec3<f32> {
    let p = dir * max(sky.nebula_color_b.a, 0.01) + sky.nebula_offset.xyz;
    let warp = vec3<f32>(
        fbm3(p + vec3<f32>(5.2, 1.3, 8.1)),
        fbm3(p + vec3<f32>(9.7, 3.1, 2.4)),
        fbm3(p + vec3<f32>(1.9, 7.7, 4.4))) - 0.5;
    let n = fbm3(p + warp * 2.2);
    let density = smoothstep(0.42, 0.78, n);
    let hue = fbm3(p * 0.55 + 17.0);
    let tone = mix(sky.nebula_color.rgb, sky.nebula_color_b.rgb, smoothstep(0.38, 0.62, hue));
    let lanes = smoothstep(0.46, 0.70, fbm3(p * 2.3 + warp + 31.0));
    return tone * (density * density * (1.0 - 0.65 * lanes) * sky.nebula_color.a);
}

// How much of the light the ring stops at `rho` planet radii from the
// centre: 0 outside it. Ringlets, a wide gap two thirds out, soft edges.
// The ring and its shadow on the planet both read it, so they agree.
fn ring_density(rho: f32) -> f32 {
    let inner = sky.planet_ring.x;
    let outer = sky.planet_ring.y;
    if (rho <= inner || rho >= outer) {
        return 0.0;
    }
    let u = (rho - inner) / max(outer - inner, 1e-5);
    let grain = 0.45 + 0.55 * value_noise(vec2<f32>(rho * 38.0, 1.0));
    let coarse = 0.55 + 0.45 * value_noise(vec2<f32>(rho * 7.0, 5.0));
    let gap = 1.0 - 0.85 * (1.0 - smoothstep(0.0, 0.035, abs(u - 0.64)));
    let ends = smoothstep(0.0, 0.06, u) * (1.0 - smoothstep(0.90, 1.0, u));
    return grain * coarse * gap * ends;
}

struct PlanetHit {
    color: vec3<f32>,   // what the planet and its ring show
    cover: f32,         // how much of the sky behind they hide
    glow: vec3<f32>,    // its atmosphere's halo, added past the limb
};

// A banded planet and its ring, drawn as a sphere a unit away: lit by the
// scene's sun, so its phase agrees with every shadow in the scene.
fn planet(dir: vec3<f32>) -> PlanetHit {
    var out: PlanetHit;
    out.color = vec3<f32>(0.0);
    out.cover = 0.0;
    out.glow = vec3<f32>(0.0);

    let c = sky.planet_dir.xyz;
    let r = sin(clamp(sky.planet_dir.w, 0.0, 1.5));
    let axis = sky.planet_axis.xyz;
    let sun = normalize(sky.sun_dir);
    // The sun's colour without its strength: the planet's own colours say
    // how bright it is
    let sun_peak = max(max(sky.sun_color.r, sky.sun_color.g), max(sky.sun_color.b, 1e-3));
    let sunlight = sky.sun_color.rgb / sun_peak;

    let b = dot(dir, c);
    let nearest = dir * b - c;             // the ray's closest point, from the centre
    let miss = length(nearest);            // its distance from the centre
    // The limb, a pixel wide
    let edge = max(fwidth(miss), 1e-6);
    let disc = clamp((r - miss) / edge + 0.5, 0.0, 1.0) * step(0.0, b);

    var t_planet = 1e9;
    if (disc > 0.0) {
        let h = sqrt(max(r * r - miss * miss, 0.0));
        t_planet = b - h;
        let n = normalize(dir * t_planet - c);
        let ndl = dot(n, sun);
        let mu = clamp(dot(n, -dir), 0.0, 1.0);
        // Bands by latitude, their edges stirred a little
        let lat = dot(n, axis);
        let stir = (fbm3(n * 5.0 + 3.0) - 0.5) * 0.16;
        let bands = sky.planet_axis.w;
        let band = 0.6 * value_noise(vec2<f32>((lat + stir) * bands, 3.7))
            + 0.4 * value_noise(vec2<f32>((lat + stir * 0.5) * bands * 2.7, 11.3));
        let albedo = mix(sky.planet_color.rgb, sky.planet_band_color.rgb,
            smoothstep(0.32, 0.68, band) * sky.planet_band_color.a);
        // A soft terminator, and the limb darker than the centre
        var lit = smoothstep(-0.06, 0.55, ndl);
        // The ring's shadow: follow the sunlight back from this point to
        // the ring's plane and ask how much the ring stops there
        if (sky.planet_ring_color.a > 0.0) {
            let across = dot(sun, axis);
            if (abs(across) > 1e-4) {
                let p = n * r;
                let s = -dot(p, axis) / across;
                if (s > 0.0) {
                    let shade = ring_density(length(p + sun * s) / r);
                    lit *= 1.0 - 0.92 * shade * sky.planet_ring_color.a;
                }
            }
        }
        let limb = mix(0.45, 1.0, sqrt(mu));
        var surface = albedo * sunlight * (lit * limb);
        // Its air: a rim that glows on the lit side and a little past it
        let rim = pow(1.0 - mu, 3.0) * smoothstep(-0.25, 0.3, ndl);
        surface += sky.planet_atmosphere.rgb * (rim * sky.planet_atmosphere.a);
        out.color = surface;
        out.cover = disc;
    }
    // The halo past the limb, toward the sun
    if (sky.planet_atmosphere.a > 0.0 && b > 0.0 && miss >= r * 0.98) {
        let away = normalize(nearest);
        let sunward = smoothstep(-0.35, 0.5, dot(away, sun));
        let halo = exp(-(miss - r) / (0.035 * r)) * sunward;
        out.glow = sky.planet_atmosphere.rgb * (halo * 0.5 * sky.planet_atmosphere.a);
    }

    // The ring: the plane through the centre across the pole
    if (sky.planet_ring_color.a > 0.0) {
        let denom = dot(dir, axis);
        if (abs(denom) > 1e-5) {
            let t_ring = dot(c, axis) / denom;
            if (t_ring > 0.0 && (t_ring < t_planet || disc < 1.0)) {
                let q = dir * t_ring - c;
                let rho = length(q) / max(r, 1e-5);
                let density = ring_density(rho);
                if (density > 0.0) {
                    var alpha = sky.planet_ring_color.a * density;
                    // In the planet's shadow?
                    let toward = dot(q, sun);
                    let off = dot(q, q) - toward * toward;
                    var light = 0.35 + 0.65 * abs(dot(axis, sun));
                    if (toward < 0.0) {
                        // Its edge a little soft, as a sun with a size leaves it
                        light *= mix(0.05, 1.0, smoothstep(r * 0.95, r * 1.05, sqrt(max(off, 0.0))));
                    }
                    let ring = sky.planet_ring_color.rgb * sunlight * light;
                    // Behind the planet it shows only where the disc doesn't
                    if (t_ring > t_planet) {
                        alpha *= 1.0 - disc;
                    }
                    out.color = mix(out.color, ring, alpha);
                    out.cover = out.cover + (1.0 - out.cover) * alpha;
                }
            }
        }
    }
    return out;
}

// ── Fragment ────────────────────────────────────────────────────────────

@fragment
fn fs_sky(in: VsOut) -> @location(0) vec4<f32> {
    let dir = normalize(in.ray_dir);
    let up = clamp(dir.y, -1.0, 1.0);

    // ── Gradient: horizon → zenith, with a haze band at the waterline ──
    let zen_t = pow(clamp(up, 0.0, 1.0), 0.62);
    var color = mix(sky.horizon_color.rgb, sky.zenith_color.rgb, zen_t);
    let haze = exp(-abs(up) * 9.0);
    color = mix(color, sky.haze_color.rgb, haze * sky.haze_color.a);

    // ── Space behind the stars: a galaxy's band and nebulae ─────────────
    var band = 0.0;
    if (sky.galaxy_color.a > 0.0) {
        band = galaxy_band(dir);
        let mottle = 0.3 + 0.7 * fbm3(dir * 3.1 + sky.nebula_offset.xyz + 41.0);
        let rift = 1.0 - 0.7 * smoothstep(0.5, 0.72, fbm3(dir * 5.3 + sky.nebula_offset.xyz + 7.0)) * band;
        color += sky.galaxy_color.rgb * (band * mottle * rift * sky.galaxy_color.a);
    }
    if (sky.nebula_color.a > 0.0) {
        color += nebula(dir);
    }

    if (sky.star_params.x > 0.5) {
        // ── Stars all round: a sky with no ground under it ──────────────
        if (sky.star_opacity > 0.001) {
            let threshold = sky.star_params.y;
            let radius = sky.star_params.z;
            // The bright ones, then a finer layer of faint ones, thicker
            // in the galaxy's band
            var stars = star_layer(dir, 90.0, threshold, radius, 0.0);
            let faint = 1.0 - (1.0 - threshold) * (1.6 + 5.0 * band);
            stars += star_layer(dir, 230.0, faint, radius * 0.5, 23.0) * 0.55;
            color += stars * sky.star_opacity;
        }
    } else
    // ── Stars: hash-cell points, twinkling, faded near the horizon ─────
    if (sky.star_opacity > 0.001 && up > 0.0) {
        let grid = 90.0;
        let cell = floor(dir * grid);
        let h = hash3(cell);
        if (h > sky.star_params.y) {
            // Star position within the cell; distance to the ray.
            let star_pos = (cell + vec3<f32>(
                hash3(cell + 1.7), hash3(cell + 4.2), hash3(cell + 9.1))) / grid;
            let d = length(normalize(star_pos) - dir);
            let core = 1.0 - smoothstep(0.0, sky.star_params.z, d);
            var twinkle = 0.7 + 0.3 * sin(sky.time * 2.5 + h * 40.0);
            if (sky.star_params.w < 1.0) {
                twinkle = mix(1.0, twinkle, sky.star_params.w);
            }
            let horizon_fade = smoothstep(0.02, 0.18, up);
            let brightness = (0.4 + 0.6 * fract(h * 91.7));
            var tint = vec3<f32>(1.0, 0.98, 0.92);
            if (sky.star_tint.x > 0.0) {
                tint = mix(tint, star_temperature(fract(h * 517.3)), sky.star_tint.x);
            }
            color += tint
                * (core * twinkle * brightness * sky.star_opacity * horizon_fade);
        }
    }

    // ── A planet in front of all that, and behind the sun's glare ───────
    var sun_shows = 1.0;
    if (sky.planet_dir.w > 0.0) {
        let body = planet(dir);
        color = mix(color, body.color, body.cover) + body.glow;
        sun_shows = 1.0 - body.cover;
    }

    // ── Sun disc + glow ─────────────────────────────────────────────────
    let sun_d = normalize(sky.sun_dir);
    let cos_ang = clamp(dot(dir, sun_d), -1.0, 1.0);
    let ang = acos(cos_ang);
    let disc = 1.0 - smoothstep(sky.sun_disc_size * 0.72, sky.sun_disc_size, ang);
    let glow_tight = pow(clamp(cos_ang, 0.0, 1.0), 160.0);
    let glow_wide = pow(clamp(cos_ang, 0.0, 1.0), 5.0);
    var sun = sky.sun_color.rgb * (disc * 1.6 + (glow_tight * 0.9 + glow_wide * 0.10) * sky.sun_glow);
    if (sun_shows < 1.0) {
        sun *= sun_shows;
    }

    // ── Clouds: FBM on the projected sky plane, occluding the sun ──────
    var cloud_alpha = 0.0;
    if (sky.cloud_coverage > 0.002 && up > 0.015) {
        // Perspective foreshortening toward the horizon for free.
        let puv = dir.xz / (dir.y + 0.18) * sky.cloud_scale
            + vec2<f32>(sky.cloud_drift_x, sky.cloud_drift_y) * sky.time;
        let n = fbm(puv);
        let threshold = 1.0 - sky.cloud_coverage;
        let edge = max(sky.cloud_density, 0.02);
        cloud_alpha = smoothstep(threshold, threshold + edge, n)
            * smoothstep(0.015, 0.12, up);    // fade at the horizon line
    }

    // Sun behind clouds; clouds pick up a touch of sun glow on their tint.
    color += sun * (1.0 - cloud_alpha * 0.92);
    let lit_cloud = sky.cloud_tint.rgb + sky.sun_color.rgb * glow_wide * 0.12;
    color = mix(color, lit_cloud, cloud_alpha * sky.cloud_tint.a);

    return vec4<f32>(color, 1.0);
}
