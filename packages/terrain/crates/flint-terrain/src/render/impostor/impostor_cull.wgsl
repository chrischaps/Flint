// The cards' cull (#1935): a workgroup a tile of one kind, for each
// camera, before the shadows. A tree is left out when the vertex stage
// would fold its card away (still its mesh, or thinned out:
// impostor_card.wgsl's test, from the same frame uniform), when its card
// lies wholly outside the camera's view, or when the depth the last frame
// drew was nearer than the card everywhere the card could cover, seen from
// the camera that drew it (the pyramid, impostor_hiz.wgsl).
//
// The trees kept are written into the tile's share of `visible` in their
// own order (a scan a 64 at a time, not an atomic count), so the tiles
// draw them as they did before the cull: depth ties go to the same card
// every frame. A share is its count, then its trees; the tile's indirect
// draw is written with it.
//
// After lod_fade.wgsl and impostor_card.wgsl.

struct ImpostorInstance {
    base: vec4<f32>,
    turn: vec4<f32>,
    thin: vec4<f32>,
};

// A tile's trees (`start..end` of `trees`), where its share of `visible`
// starts, and its canopy's index (#1936; all ones: none)
struct TileShare {
    start: u32,
    end: u32,
    first: u32,
    canopy: u32,
};

// One tile's indirect draw (wgpu's DrawIndirectArgs)
struct DrawArgs {
    vertex_count: u32,
    instance_count: u32,
    first_vertex: u32,
    first_instance: u32,
};

struct CullView {
    // The camera the depth pyramid was drawn from
    last_view_proj: mat4x4<f32>,
    // This camera's planes, facing in, unit normals: left, right, bottom,
    // top, near, far
    planes: array<vec4<f32>, 6>,
    // The depth's width and height in pixels, the pyramid's levels, and 1
    // when the pyramid is to be read
    pyramid: vec4<f32>,
};

@group(0) @binding(0) var<uniform> kind: ImpostorKind;
@group(0) @binding(1) var<storage, read> trees: array<ImpostorInstance>;
@group(0) @binding(2) var<storage, read_write> visible: array<u32>;
@group(0) @binding(3) var<storage, read_write> args: array<DrawArgs>;
@group(0) @binding(4) var<uniform> frame: ImpostorFrame;
@group(0) @binding(5) var<storage, read> shares: array<TileShare>;
// Each canopy tile's centre (#1936), which its handover is measured to
@group(0) @binding(6) var<storage, read> canopy_tiles: array<vec4<f32>>;

@group(1) @binding(0) var<uniform> view: CullView;
@group(1) @binding(1) var pyramid: texture_2d<f32>;

const GROUP: u32 = 64u;

var<workgroup> share: TileShare;
var<workgroup> scan: array<u32, 64>;

// Whether the last frame's depth hid the box `c` +- `r` everywhere it
// covered, from the camera that drew it. Unknown is never hidden: a box
// behind that camera, across its near plane or partly off its picture.
fn hidden(c: vec3<f32>, r: f32) -> bool {
    var lo = vec2<f32>(1e9);
    var hi = vec2<f32>(-1e9);
    var near = 1.0;
    for (var k = 0u; k < 8u; k = k + 1u) {
        let corner = c + vec3<f32>(
            select(-r, r, (k & 1u) != 0u),
            select(-r, r, (k & 2u) != 0u),
            select(-r, r, (k & 4u) != 0u),
        );
        let p = view.last_view_proj * vec4<f32>(corner, 1.0);
        if (p.w <= 1e-4) {
            return false;
        }
        let ndc = p.xyz / p.w;
        lo = min(lo, ndc.xy);
        hi = max(hi, ndc.xy);
        near = min(near, ndc.z);
    }
    if (near <= 0.0 || lo.x < -1.0 || lo.y < -1.0 || hi.x > 1.0 || hi.y > 1.0) {
        return false;
    }
    // Its rectangle in the depth's pixels (y down)
    let size = view.pyramid.xy;
    let last = vec2<u32>(size) - 1u;
    let a = min(vec2<u32>(vec2<f32>((lo.x * 0.5 + 0.5) * size.x, (0.5 - hi.y * 0.5) * size.y)), last);
    let b = min(vec2<u32>(vec2<f32>((hi.x * 0.5 + 0.5) * size.x, (0.5 - lo.y * 0.5) * size.y)), last);
    // The level whose texels (2^(level + 1) pixels a side) are at least as
    // wide as the rectangle, so it spans two of them at most each way
    let span = f32(max(b.x - a.x, b.y - a.y) + 1u);
    let level = u32(max(i32(ceil(log2(span))) - 1, 0));
    if (level >= u32(view.pyramid.z)) {
        return false;
    }
    // A level's last texel holds the pixels past it (an odd size's), so
    // a texel past the edge is the last one
    let most = textureDimensions(pyramid, level) - 1u;
    let t1 = min(b >> vec2<u32>(level + 1u), most);
    let t0 = min(a >> vec2<u32>(level + 1u), t1);
    let far = max(
        max(textureLoad(pyramid, t0, level).r, textureLoad(pyramid, vec2<u32>(t1.x, t0.y), level).r),
        max(textureLoad(pyramid, vec2<u32>(t0.x, t1.y), level).r, textureLoad(pyramid, t1, level).r),
    );
    return near > far;
}

// Whether tree `i`'s card is drawn for this camera
fn keeps(i: u32) -> bool {
    let tree = trees[i];
    let shown = card_shown(tree.base.xyz, tree.turn.zw, tree.thin.xy, frame.eye.xyz, frame.light.w);
    if (!card_drawn(shown)) {
        return false;
    }
    // The card's centre, and how far from it any corner can reach: each of
    // its half sides is at most the views' half square and the box's
    // half diagonal (impostor_shader.wgsl's `card`)
    let sized = card_sized(tree.base.w, shown);
    let center = tree.base.xyz + turned(kind.center.xyz * sized, tree.turn.x, tree.turn.y);
    let reach = 1.4143 * min(kind.center.w * sized.x, length(kind.extent.xyz * sized)) + 0.01;
    for (var p = 0u; p < 6u; p = p + 1u) {
        let plane = view.planes[p];
        if (dot(plane.xyz, center) + plane.w < -reach) {
            return false;
        }
    }
    return !(view.pyramid.w > 0.5 && hidden(center, reach));
}

@compute @workgroup_size(64)
fn cs_cull(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let t = group.x + group.y * groups.x;
    if (t >= arrayLength(&shares)) {
        return;
    }
    if (lane == 0u) {
        share = shares[t];
    }
    let s = workgroupUniformLoad(&share);
    var kept = 0u;
    // A tile its canopy has wholly taken over (#1936) draws no card, and
    // none of its trees is looked at: the far forest's cull costs a tile
    var end = s.end;
    if (s.canopy != 0xffffffffu
        && canopy_amount(canopy_tiles[s.canopy].xyz, frame.eye.xyz, frame.light.w) >= 1.0) {
        end = s.start;
    }
    for (var at = s.start; at < end; at = at + GROUP) {
        let i = at + lane;
        var keep = 0u;
        if (i < end && keeps(i)) {
            keep = 1u;
        }
        // How many of the lanes up to this one keep theirs
        scan[lane] = keep;
        workgroupBarrier();
        for (var stride = 1u; stride < GROUP; stride = stride * 2u) {
            var below = 0u;
            if (lane >= stride) {
                below = scan[lane - stride];
            }
            workgroupBarrier();
            scan[lane] = scan[lane] + below;
            workgroupBarrier();
        }
        if (keep == 1u) {
            visible[s.first + 1u + kept + scan[lane] - 1u] = i;
        }
        kept = kept + workgroupUniformLoad(&scan[GROUP - 1u]);
        workgroupBarrier();
    }
    if (lane == 0u) {
        visible[s.first] = kept;
        args[t] = DrawArgs(select(0u, 6u, kept > 0u), kept, 0u, 0u);
    }
}
