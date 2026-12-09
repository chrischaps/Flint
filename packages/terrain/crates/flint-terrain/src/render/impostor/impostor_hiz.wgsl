// The depth pyramid the cards' cull reads (#1935): after the scene pass,
// the camera's single-sample depth halved level by level, each texel the
// farthest depth under it, so a card nearer than none of a texel is hidden
// wherever that texel reaches. Level 0 is half the depth's size.
//
// Sizes halve rounding down (a texture's mips), so a level's last texel of
// an odd-sized level below takes the third texel too: every pixel is under
// one texel of each level.

@group(0) @binding(0) var depth: texture_depth_2d;
@group(0) @binding(1) var first: texture_storage_2d<r32float, write>;

@group(0) @binding(2) var finer: texture_2d<f32>;
@group(0) @binding(3) var coarser: texture_storage_2d<r32float, write>;

// How many of the level below a texel takes each way: two, three for the
// last of an odd size
fn taken(at: vec2<u32>, size: vec2<u32>, below: vec2<u32>) -> vec2<u32> {
    let odd = (below & vec2<u32>(1u)) == vec2<u32>(1u);
    let last = at == size - 1u;
    return select(vec2<u32>(2u), vec2<u32>(3u), odd & last);
}

@compute @workgroup_size(8, 8)
fn cs_first(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(first);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let below = textureDimensions(depth);
    let n = taken(id.xy, size, below);
    var far = 0.0;
    for (var y = 0u; y < 3u; y = y + 1u) {
        for (var x = 0u; x < 3u; x = x + 1u) {
            if (x < n.x && y < n.y) {
                let p = min(id.xy * 2u + vec2<u32>(x, y), below - 1u);
                far = max(far, textureLoad(depth, p, 0));
            }
        }
    }
    textureStore(first, id.xy, vec4<f32>(far, 0.0, 0.0, 0.0));
}

@compute @workgroup_size(8, 8)
fn cs_down(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(coarser);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let below = textureDimensions(finer);
    let n = taken(id.xy, size, below);
    var far = 0.0;
    for (var y = 0u; y < 3u; y = y + 1u) {
        for (var x = 0u; x < 3u; x = x + 1u) {
            if (x < n.x && y < n.y) {
                let p = min(id.xy * 2u + vec2<u32>(x, y), below - 1u);
                far = max(far, textureLoad(finer, p, 0).r);
            }
        }
    }
    textureStore(coarser, id.xy, vec4<f32>(far, 0.0, 0.0, 0.0));
}
