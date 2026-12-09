// The scene's 4x colour resolve by hand (#1941), where the backend's own
// isn't the same twice: DX12's resolve of the Rgba16Float target rounds a
// pixel whose samples differ (a triangle edge inside a textured mesh) to
// one half-float step or the next from frame to frame, on one binary and
// one GPU. Here the four samples are summed in one fixed order in f32 and
// quartered, so the same samples always give the same pixel.

@group(0) @binding(0)
var msaa_color: texture_multisampled_2d<f32>;

@vertex
fn vs_fullscreen(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4<f32> {
    let x = f32(i32(vid & 1u) * 4 - 1);
    let y = f32(i32(vid >> 1u) * 4 - 1);
    return vec4<f32>(x, y, 0.0, 1.0);
}

@fragment
fn fs_resolve(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let c = vec2<i32>(position.xy);
    let a = textureLoad(msaa_color, c, 0) + textureLoad(msaa_color, c, 1);
    let b = textureLoad(msaa_color, c, 2) + textureLoad(msaa_color, c, 3);
    return (a + b) * 0.25;
}
