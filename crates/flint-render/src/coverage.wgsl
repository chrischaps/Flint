// The style veil's texel (#290, ADR 0141 section 7): how much of what is
// behind a translucent surface it hides, "over" blended (premultiplied, red
// only) into the R8Unorm veil the style mask reads. A feature whose draws
// answer `Coverage::Own` draws its veils through its own vertex stage over
// this and `fog_veil.wgsl`'s texels, so what a veil pixel means stays the
// core's.
fn style_veil_texel(coverage: f32) -> vec4<f32> {
    let c = clamp(coverage, 0.0, 1.0);
    return vec4<f32>(c, c, c, c);
}
