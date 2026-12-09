// A dithered handover at a distance (#1892): one thing drawn two ways, a
// model's mesh near and its impostor far, traded over a band of camera
// distances a pixel at a time, so neither pops. Both sides compute the
// same amount from the same distance and test it against the same pixel's
// threshold, the mesh keeping a pixel while `lod_dither >= amount` and the
// impostor while `lod_dither < amount`: wherever both cover a pixel,
// exactly one of them draws it.
//
// The mesh side is the core's faded instanced draw (shader.wgsl's
// `fs_faded`); the impostor side is a render feature's, which takes this
// file from the prelude (`wgsl::LOD_FADE`).

// How far through its handover a thing `distance` metres from the camera
// is: 0 at `band.x` and nearer, 1 at `band.y` and past. A band whose end
// isn't past its start hands nothing over: 0 everywhere.
fn lod_fade_amount(distance: f32, band: vec2<f32>) -> f32 {
    if (band.y <= band.x) {
        return 0.0;
    }
    return clamp((distance - band.x) / (band.y - band.x), 0.0, 1.0);
}

// One of a 2x2 ordered dither's thresholds, 0 to 3
fn lod_bayer2(x: u32, y: u32) -> u32 {
    return (((x ^ y) & 1u) << 1u) | (y & 1u);
}

// A pixel's threshold in the 4x4 ordered dither, (k + 0.5) / 16 for k in
// 0..16: every threshold once in each 4x4 block, so an amount of a half
// keeps exactly half of a block's pixels
fn lod_dither(frag_xy: vec2<f32>) -> f32 {
    let x = u32(frag_xy.x);
    let y = u32(frag_xy.y);
    let k = lod_bayer2(x & 1u, y & 1u) * 4u + lod_bayer2((x >> 1u) & 1u, (y >> 1u) & 1u);
    return (f32(k) + 0.5) / 16.0;
}
