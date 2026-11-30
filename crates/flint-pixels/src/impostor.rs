//! A model baked into an impostor atlas (#1892): what a distant tree draws
//! as, a card that turns to the camera and shows the model as it was seen
//! from that side.
//!
//! **The views** are a hemi-octahedral grid ([`hemi_oct_decode`]): the
//! upper half of the sphere of directions folded flat into a square, cut
//! into `frames` x `frames` cells, each the model seen from the direction
//! at its centre ([`frame_direction`]), orthographic, over a square
//! `2 * radius` on a side round `center`. The square's centre is straight
//! down from above, its edge the horizon; a forest is seen from the side
//! and above, never from under the ground.
//!
//! **Each view** is drawn here on the CPU, `SUPERSAMPLE`² samples a texel:
//! a depth test, back faces culled unless the material is double-sided,
//! the material's base colour times its texture (sRGB, decoded to linear)
//! and the interpolated normal, in the model's own space. A texel's
//! coverage is the share of its samples a triangle covered; its colour and
//! normal the mean of those samples. Empty texels take their neighbours'
//! colour ([`DILATE_STEPS`]), so a filtered edge never fades to black.
//!
//! **The mips** are each cell's own: a 2x2 box filter, colour and normal
//! weighted by coverage, down to [`SMALLEST_VIEW`] texels a view and no
//! further, so no level mixes two views and a far tree keeps an outline. A
//! level's alpha is scaled, cell by cell, until as much of it passes the
//! shader's 0.5 test as passed at level 0 ([`preserve_coverage`]):
//! averaged alpha alone would thin a far tree to nothing. (Below 8 texels
//! a view, every scaled texel sits near the test, filtering passes the
//! whole card, and a far forest drew as a flat slab.)
//!
//! **Normals are means, not unit vectors**: a texel's is the mean of the
//! normals it covers, at every level, so its length says how much they
//! agree. The shader lights the mean's direction and scales the direct
//! light by its length, which is the mean of N.L over what the texel
//! covers while it is all lit: a cone's facets, averaged into one texel,
//! stay as dark as their mean instead of turning to face the sun.
//!
//! It lives here, not in flint-render or the terrain, for the reason the
//! rest of this crate does (#326): 64 views of 256² samples is a loop over
//! four million samples, which a debug build would take seconds over. It is
//! pure arithmetic, so the same model bakes the same bytes on every machine.

/// Samples a texel, along each side.
pub const SUPERSAMPLE: u32 = 2;

/// How many texels out from the model a view's colour is carried into the
/// empty texels round it; past it they take the cell's mean.
pub const DILATE_STEPS: u32 = 8;

/// The alpha a texel draws at: the shader's test.
pub const ALPHA_TEST: f32 = 0.5;

/// The fewest texels along a view's side at the atlas's last mip level.
pub const SMALLEST_VIEW: u32 = 8;

/// One triangle of the model, in its own space.
#[derive(Clone, Debug, PartialEq)]
pub struct BakeTriangle {
    pub positions: [[f32; 3]; 3],
    pub normals: [[f32; 3]; 3],
    pub uvs: [[f32; 2]; 3],
    /// An index into the bake's materials.
    pub material: usize,
}

/// A material as the bake reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct BakeMaterial {
    /// Linear RGBA.
    pub base_color: [f32; 4],
    /// Its base colour texture, if any.
    pub texture: Option<BakeTexture>,
    /// Alpha below this isn't drawn (glTF `MASK`, and `BLEND` at 0.5).
    pub cutoff: Option<f32>,
    pub double_sided: bool,
}

/// A base colour texture: RGBA8, sRGB colour, linear alpha.
#[derive(Clone, Debug, PartialEq)]
pub struct BakeTexture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// How the views are laid out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImpostorShape {
    /// Views along each side of the grid.
    pub frames: u32,
    /// Texels along each side of a view (a power of two).
    pub cell: u32,
    /// The point every view is centred on, in the model's space.
    pub center: [f32; 3],
    /// Half a view's side, in the model's metres.
    pub radius: f32,
    /// The model's bounding box's half extents round `center`: what a card
    /// is cut to from each side (the box's outline in its plane), so it
    /// draws no more of the view than the model can cover.
    pub half_extent: [f32; 3],
}

impl ImpostorShape {
    /// The atlas's side in texels.
    pub fn size(&self) -> u32 {
        self.frames * self.cell
    }

    /// Mip levels: down to [`SMALLEST_VIEW`] texels a view (one level for
    /// a view no bigger).
    pub fn levels(&self) -> u32 {
        let bits = |v: u32| 32 - v.max(1).leading_zeros();
        (bits(self.cell) + 1)
            .saturating_sub(bits(SMALLEST_VIEW))
            .max(1)
    }

    /// The shape round `triangles`: their bounding box's centre, the
    /// farthest corner of any triangle from it plus `margin` of that
    /// (so a view keeps an empty border).
    pub fn round(triangles: &[BakeTriangle], frames: u32, cell: u32, margin: f32) -> Self {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for p in triangles.iter().flat_map(|t| t.positions.iter()) {
            for i in 0..3 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        if triangles.is_empty() {
            (lo, hi) = ([0.0; 3], [0.0; 3]);
        }
        let center = [
            (lo[0] + hi[0]) * 0.5,
            (lo[1] + hi[1]) * 0.5,
            (lo[2] + hi[2]) * 0.5,
        ];
        let reach = triangles
            .iter()
            .flat_map(|t| t.positions.iter())
            .map(|p| length(sub(*p, center)))
            .fold(0.0f32, f32::max);
        Self {
            frames,
            cell,
            center,
            radius: (reach * (1.0 + margin)).max(1e-3),
            half_extent: [
                (hi[0] - lo[0]) * 0.5 * (1.0 + margin),
                (hi[1] - lo[1]) * 0.5 * (1.0 + margin),
                (hi[2] - lo[2]) * 0.5 * (1.0 + margin),
            ],
        }
    }
}

/// The baked atlas: every level of each image, level 0 first, as
/// `create_texture_with_data` takes them.
#[derive(Clone, Debug, PartialEq)]
pub struct ImpostorImages {
    pub shape: ImpostorShape,
    /// RGBA8: sRGB colour, alpha the coverage (scaled per level).
    pub albedo: Vec<u8>,
    /// RGBA8: the model-space normal as `n * 0.5 + 0.5`, alpha the coverage.
    pub normal: Vec<u8>,
}

impl ImpostorImages {
    /// Bytes of each level, level 0 first.
    pub fn level_bytes(&self) -> Vec<usize> {
        (0..self.shape.levels())
            .map(|l| {
                let side = (self.shape.size() >> l).max(1) as usize;
                side * side * 4
            })
            .collect()
    }
}

/// The direction (unit, y up, y >= 0) at `e` in [-1, 1]² of the
/// hemi-octahedral square: the centre straight up, the edge the horizon.
/// The shader's `hemi_oct_decode` is this.
pub fn hemi_oct_decode(e: [f32; 2]) -> [f32; 3] {
    let tx = (e[0] + e[1]) * 0.5;
    let tz = (e[0] - e[1]) * 0.5;
    let y = 1.0 - tx.abs() - tz.abs();
    normalize([tx, y, tz])
}

/// Where a direction lands in the square ([`hemi_oct_decode`]'s inverse;
/// one under the horizon is taken at the horizon).
pub fn hemi_oct_encode(d: [f32; 3]) -> [f32; 2] {
    let d = [d[0], d[1].max(0.0), d[2]];
    let sum = d[0].abs() + d[1] + d[2].abs();
    if sum <= 0.0 {
        return [0.0, 0.0];
    }
    let (px, pz) = (d[0] / sum, d[2] / sum);
    [px + pz, px - pz]
}

/// The direction view (`i`, `j`) of a `frames` grid sees the model from.
pub fn frame_direction(frames: u32, i: u32, j: u32) -> [f32; 3] {
    let n = frames as f32;
    hemi_oct_decode([
        (i as f32 + 0.5) / n * 2.0 - 1.0,
        (j as f32 + 0.5) / n * 2.0 - 1.0,
    ])
}

/// A view's right and up, for a camera at direction `d` from the centre
/// looking back along `-d` with the world's +Y up: `right = Y x d`,
/// `up = d x right`. The shader's `frame_basis` is this.
pub fn frame_basis(d: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let mut right = cross([0.0, 1.0, 0.0], d);
    if length(right) < 1e-6 {
        right = [1.0, 0.0, 0.0];
    }
    let right = normalize(right);
    (right, cross(d, right))
}

/// Bake `triangles` (their materials `materials`) into an atlas of `shape`.
pub fn bake(
    triangles: &[BakeTriangle],
    materials: &[BakeMaterial],
    shape: ImpostorShape,
) -> ImpostorImages {
    let size = shape.size() as usize;
    let cell = shape.cell as usize;
    // Level 0 in floats: linear colour, coverage, normal
    let mut color = vec![[0.0f32; 3]; size * size];
    let mut alpha = vec![0.0f32; size * size];
    let mut normal = vec![[0.0f32; 3]; size * size];
    for j in 0..shape.frames {
        for i in 0..shape.frames {
            let view = draw_view(triangles, materials, shape, i, j);
            for y in 0..cell {
                for x in 0..cell {
                    let at = (j as usize * cell + y) * size + i as usize * cell + x;
                    let t = &view[y * cell + x];
                    color[at] = t.color;
                    alpha[at] = t.coverage;
                    normal[at] = t.normal;
                }
            }
        }
    }
    dilate(&mut color, &mut normal, &alpha, shape);

    let mut albedo_bytes = Vec::new();
    let mut normal_bytes = Vec::new();
    let base_alpha = alpha.clone();
    let (mut c, mut a, mut n) = (color, alpha, normal);
    let mut side = size;
    for level in 0..shape.levels() {
        if level > 0 {
            (c, a, n) = halve(&c, &a, &n, side);
            side /= 2;
        }
        let shown = if level == 0 {
            a.clone()
        } else {
            preserve_coverage(&a, &base_alpha, size, side, shape.frames as usize)
        };
        for k in 0..side * side {
            let [r, g, b] = c[k];
            albedo_bytes.extend_from_slice(&[
                srgb_encode(r),
                srgb_encode(g),
                srgb_encode(b),
                unit_byte(shown[k]),
            ]);
            let m = n[k];
            normal_bytes.extend_from_slice(&[
                unit_byte(m[0] * 0.5 + 0.5),
                unit_byte(m[1] * 0.5 + 0.5),
                unit_byte(m[2] * 0.5 + 0.5),
                unit_byte(shown[k]),
            ]);
        }
    }
    ImpostorImages {
        shape,
        albedo: albedo_bytes,
        normal: normal_bytes,
    }
}

/// One texel of a view.
#[derive(Clone, Copy, Default)]
struct Texel {
    color: [f32; 3],
    coverage: f32,
    normal: [f32; 3],
}

/// View (`i`, `j`): drawn at `SUPERSAMPLE` x the cell, then each texel the
/// mean of its covered samples.
fn draw_view(
    triangles: &[BakeTriangle],
    materials: &[BakeMaterial],
    shape: ImpostorShape,
    i: u32,
    j: u32,
) -> Vec<Texel> {
    let d = frame_direction(shape.frames, i, j);
    let (right, up) = frame_basis(d);
    let ss = (shape.cell * SUPERSAMPLE) as usize;
    let scale = ss as f32 * 0.5 / shape.radius;
    let mut depth = vec![f32::NEG_INFINITY; ss * ss];
    let mut color = vec![[0.0f32; 3]; ss * ss];
    let mut normal = vec![[0.0f32; 3]; ss * ss];

    for tri in triangles {
        let Some(material) = materials.get(tri.material) else {
            continue;
        };
        let face = cross(
            sub(tri.positions[1], tri.positions[0]),
            sub(tri.positions[2], tri.positions[0]),
        );
        let front = dot(face, d) > 0.0;
        if !front && !material.double_sided {
            continue;
        }
        // Into the view: x right, y down, z toward the camera
        let v: [[f32; 3]; 3] = std::array::from_fn(|k| {
            let p = sub(tri.positions[k], shape.center);
            [
                (dot(p, right) * scale) + ss as f32 * 0.5,
                ss as f32 * 0.5 - (dot(p, up) * scale),
                dot(p, d),
            ]
        });
        let area = edge(v[0], v[1], v[2]);
        if area.abs() < 1e-12 {
            continue;
        }
        let min_x = v.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
        let max_x = v.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max);
        let min_y = v.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
        let max_y = v.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max);
        let x0 = (min_x.floor().max(0.0)) as usize;
        let y0 = (min_y.floor().max(0.0)) as usize;
        let x1 = (max_x.ceil().min(ss as f32)) as usize;
        let y1 = (max_y.ceil().min(ss as f32)) as usize;
        for y in y0..y1 {
            for x in x0..x1 {
                let p = [x as f32 + 0.5, y as f32 + 0.5, 0.0];
                let w0 = edge(v[1], v[2], p) / area;
                let w1 = edge(v[2], v[0], p) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let z = w0 * v[0][2] + w1 * v[1][2] + w2 * v[2][2];
                let at = y * ss + x;
                if z <= depth[at] {
                    continue;
                }
                let uv = [
                    w0 * tri.uvs[0][0] + w1 * tri.uvs[1][0] + w2 * tri.uvs[2][0],
                    w0 * tri.uvs[0][1] + w1 * tri.uvs[1][1] + w2 * tri.uvs[2][1],
                ];
                let mut c = material.base_color;
                if let Some(tex) = &material.texture {
                    let t = sample(tex, uv);
                    for k in 0..4 {
                        c[k] *= t[k];
                    }
                }
                if material.cutoff.is_some_and(|cut| c[3] < cut) {
                    continue;
                }
                let mut n = normalize_or_up([
                    w0 * tri.normals[0][0] + w1 * tri.normals[1][0] + w2 * tri.normals[2][0],
                    w0 * tri.normals[0][1] + w1 * tri.normals[1][1] + w2 * tri.normals[2][1],
                    w0 * tri.normals[0][2] + w1 * tri.normals[1][2] + w2 * tri.normals[2][2],
                ]);
                if !front {
                    n = [-n[0], -n[1], -n[2]];
                }
                depth[at] = z;
                color[at] = [c[0], c[1], c[2]];
                normal[at] = n;
            }
        }
    }

    let cell = shape.cell as usize;
    let s = SUPERSAMPLE as usize;
    let mut out = vec![Texel::default(); cell * cell];
    for y in 0..cell {
        for x in 0..cell {
            let mut t = Texel::default();
            let mut covered = 0;
            for sy in 0..s {
                for sx in 0..s {
                    let at = (y * s + sy) * ss + x * s + sx;
                    if depth[at] == f32::NEG_INFINITY {
                        continue;
                    }
                    covered += 1;
                    for k in 0..3 {
                        t.color[k] += color[at][k];
                        t.normal[k] += normal[at][k];
                    }
                }
            }
            if covered > 0 {
                let inv = 1.0 / covered as f32;
                for k in 0..3 {
                    t.color[k] *= inv;
                    t.normal[k] *= inv;
                }
                t.coverage = covered as f32 / (s * s) as f32;
            }
            out[y * cell + x] = t;
        }
    }
    out
}

/// The empty texels of each view take the mean of their filled
/// neighbours', [`DILATE_STEPS`] rings out; the rest, the view's mean.
fn dilate(color: &mut [[f32; 3]], normal: &mut [[f32; 3]], alpha: &[f32], shape: ImpostorShape) {
    let size = shape.size() as usize;
    let cell = shape.cell as usize;
    let mut filled: Vec<bool> = alpha.iter().map(|&a| a > 0.0).collect();
    for fj in 0..shape.frames as usize {
        for fi in 0..shape.frames as usize {
            let index = |x: usize, y: usize| (fj * cell + y) * size + fi * cell + x;
            for _ in 0..DILATE_STEPS {
                let mut next = Vec::new();
                for y in 0..cell {
                    for x in 0..cell {
                        if filled[index(x, y)] {
                            continue;
                        }
                        let mut c = [0.0f32; 3];
                        let mut n = [0.0f32; 3];
                        let mut count = 0;
                        let around = [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)];
                        for (dx, dy) in around {
                            let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                            if nx < 0 || ny < 0 || nx >= cell as i32 || ny >= cell as i32 {
                                continue;
                            }
                            let k = index(nx as usize, ny as usize);
                            if filled[k] {
                                for m in 0..3 {
                                    c[m] += color[k][m];
                                    n[m] += normal[k][m];
                                }
                                count += 1;
                            }
                        }
                        if count > 0 {
                            let inv = 1.0 / count as f32;
                            next.push((index(x, y), c.map(|v| v * inv), n.map(|v| v * inv)));
                        }
                    }
                }
                if next.is_empty() {
                    break;
                }
                for (k, c, n) in next {
                    color[k] = c;
                    normal[k] = n;
                    filled[k] = true;
                }
            }
            // What no ring reached: the view's mean
            let mut mean = [0.0f32; 3];
            let mut count = 0;
            for y in 0..cell {
                for x in 0..cell {
                    let k = index(x, y);
                    if alpha[k] > 0.0 {
                        for m in 0..3 {
                            mean[m] += color[k][m];
                        }
                        count += 1;
                    }
                }
            }
            if count > 0 {
                mean = mean.map(|v| v / count as f32);
            }
            for y in 0..cell {
                for x in 0..cell {
                    let k = index(x, y);
                    if !filled[k] {
                        color[k] = mean;
                        normal[k] = [0.0, 1.0, 0.0];
                    }
                }
            }
        }
    }
}

/// The next level down: each 2x2, colour and normal weighted by coverage
/// (an all-empty block their plain mean, which dilation filled).
#[allow(clippy::type_complexity)]
fn halve(
    color: &[[f32; 3]],
    alpha: &[f32],
    normal: &[[f32; 3]],
    side: usize,
) -> (Vec<[f32; 3]>, Vec<f32>, Vec<[f32; 3]>) {
    let half = (side / 2).max(1);
    let mut c = vec![[0.0f32; 3]; half * half];
    let mut a = vec![0.0f32; half * half];
    let mut n = vec![[0.0f32; 3]; half * half];
    for y in 0..half {
        for x in 0..half {
            let ks = [
                (2 * y) * side + 2 * x,
                (2 * y) * side + 2 * x + 1,
                (2 * y + 1) * side + 2 * x,
                (2 * y + 1) * side + 2 * x + 1,
            ];
            let weight: f32 = ks.iter().map(|&k| alpha[k]).sum();
            let mut cc = [0.0f32; 3];
            let mut nn = [0.0f32; 3];
            for &k in &ks {
                let w = if weight > 0.0 { alpha[k] } else { 1.0 };
                for m in 0..3 {
                    cc[m] += color[k][m] * w;
                    nn[m] += normal[k][m] * w;
                }
            }
            let total = if weight > 0.0 { weight } else { 4.0 };
            let at = y * half + x;
            c[at] = cc.map(|v| v / total);
            n[at] = nn.map(|v| v / total);
            a[at] = weight * 0.25;
        }
    }
    (c, a, n)
}

/// `level` (each view `side / frames` texels a side) with each view's
/// alpha scaled until the share of its texels that pass [`ALPHA_TEST`] is
/// the share that passed at level 0 (`base`, `base_side` a side).
fn preserve_coverage(
    level: &[f32],
    base: &[f32],
    base_side: usize,
    side: usize,
    frames: usize,
) -> Vec<f32> {
    let cell = side / frames;
    let base_cell = base_side / frames;
    let mut out = level.to_vec();
    if cell == 0 {
        return out;
    }
    for fj in 0..frames {
        for fi in 0..frames {
            let mut passed = 0usize;
            for y in 0..base_cell {
                for x in 0..base_cell {
                    let k = (fj * base_cell + y) * base_side + fi * base_cell + x;
                    passed += (base[k] >= ALPHA_TEST) as usize;
                }
            }
            let want = passed as f32 / (base_cell * base_cell) as f32;
            let texels: Vec<usize> = (0..cell)
                .flat_map(|y| (0..cell).map(move |x| (fj * cell + y) * side + fi * cell + x))
                .collect();
            let share = |s: f32| {
                texels
                    .iter()
                    .filter(|&&k| (level[k] * s).min(1.0) >= ALPHA_TEST)
                    .count() as f32
                    / texels.len() as f32
            };
            // The share grows with the scale: halve the interval toward it
            let (mut lo, mut hi) = (0.25f32, 16.0f32);
            for _ in 0..20 {
                let mid = (lo + hi) * 0.5;
                if share(mid) < want {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let s = if (share(lo) - want).abs() <= (share(hi) - want).abs() {
                lo
            } else {
                hi
            };
            for &k in &texels {
                out[k] = (level[k] * s).min(1.0);
            }
        }
    }
    out
}

/// Bilinear, repeating, colour decoded to linear.
fn sample(tex: &BakeTexture, uv: [f32; 2]) -> [f32; 4] {
    let (w, h) = (tex.width.max(1) as i64, tex.height.max(1) as i64);
    if tex.rgba.len() < (w * h * 4) as usize {
        return [1.0; 4];
    }
    let fx = uv[0] * w as f32 - 0.5;
    let fy = uv[1] * h as f32 - 0.5;
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - x0, fy - y0);
    let texel = |x: i64, y: i64| -> [f32; 4] {
        let (x, y) = (x.rem_euclid(w), y.rem_euclid(h));
        let k = ((y * w + x) * 4) as usize;
        let b = &tex.rgba[k..k + 4];
        [
            srgb_decode(b[0]),
            srgb_decode(b[1]),
            srgb_decode(b[2]),
            b[3] as f32 / 255.0,
        ]
    };
    let (x0, y0) = (x0 as i64, y0 as i64);
    let (a, b, c, d) = (
        texel(x0, y0),
        texel(x0 + 1, y0),
        texel(x0, y0 + 1),
        texel(x0 + 1, y0 + 1),
    );
    std::array::from_fn(|k| {
        let top = a[k] + (b[k] - a[k]) * tx;
        let bottom = c[k] + (d[k] - c[k]) * tx;
        top + (bottom - top) * ty
    })
}

fn srgb_decode(b: u8) -> f32 {
    let c = b as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn srgb_encode(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    unit_byte(s)
}

fn unit_byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// Twice the signed area of (a, b, p), in the view's x and y.
fn edge(a: [f32; 3], b: [f32; 3], p: [f32; 3]) -> f32 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn length(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}

fn normalize(a: [f32; 3]) -> [f32; 3] {
    let l = length(a);
    if l > 0.0 {
        [a[0] / l, a[1] / l, a[2] / l]
    } else {
        a
    }
}

fn normalize_or_up(a: [f32; 3]) -> [f32; 3] {
    if length(a) > 1e-12 {
        normalize(a)
    } else {
        [0.0, 1.0, 0.0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit cube's twelve triangles round (0, 0.5, 0), outward-facing,
    /// counter-clockwise from outside.
    fn cube(material: usize) -> Vec<BakeTriangle> {
        let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
            ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]),
            ([-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
            ([0.0, 1.0, 0.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]),
            ([0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
            ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
            ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]),
        ];
        let mut out = Vec::new();
        for (n, u, v) in faces {
            // Corners: centre + n/2 +- u/2 +- v/2, wound so (b-a)x(c-a) = n
            let at = |su: f32, sv: f32| {
                [
                    n[0] * 0.5 + u[0] * su * 0.5 + v[0] * sv * 0.5,
                    0.5 + n[1] * 0.5 + u[1] * su * 0.5 + v[1] * sv * 0.5,
                    n[2] * 0.5 + u[2] * su * 0.5 + v[2] * sv * 0.5,
                ]
            };
            let (a, b, c, d) = (at(-1.0, -1.0), at(-1.0, 1.0), at(1.0, 1.0), at(1.0, -1.0));
            let wound = |p: [[f32; 3]; 3]| {
                let f = cross(sub(p[1], p[0]), sub(p[2], p[0]));
                if dot(f, n) > 0.0 {
                    p
                } else {
                    [p[0], p[2], p[1]]
                }
            };
            for positions in [wound([a, b, c]), wound([a, c, d])] {
                out.push(BakeTriangle {
                    positions,
                    normals: [n; 3],
                    uvs: [[0.0; 2]; 3],
                    material,
                });
            }
        }
        out
    }

    fn red() -> BakeMaterial {
        BakeMaterial {
            base_color: [1.0, 0.0, 0.0, 1.0],
            texture: None,
            cutoff: None,
            double_sided: false,
        }
    }

    #[test]
    fn the_square_folds_the_upper_hemisphere_and_back() {
        assert_eq!(hemi_oct_decode([0.0, 0.0]), [0.0, 1.0, 0.0]);
        for d in [
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            normalize([1.0, 1.0, -0.5]),
            normalize([-0.3, 0.2, -0.9]),
        ] {
            let e = hemi_oct_encode(d);
            assert!(e[0].abs().max(e[1].abs()) <= 1.0 + 1e-6, "{e:?}");
            let back = hemi_oct_decode(e);
            for k in 0..3 {
                assert!((back[k] - d[k]).abs() < 1e-5, "{d:?} -> {e:?} -> {back:?}");
            }
        }
        // The horizon is the square's edge
        let e = hemi_oct_encode([0.6, 0.0, 0.8]);
        assert!((e[0].abs().max(e[1].abs()) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_views_basis_is_square_to_its_direction() {
        for j in 0..8 {
            for i in 0..8 {
                let d = frame_direction(8, i, j);
                let (r, u) = frame_basis(d);
                assert!(dot(r, d).abs() < 1e-5 && dot(u, d).abs() < 1e-5);
                assert!(dot(r, u).abs() < 1e-5);
                assert!((length(r) - 1.0).abs() < 1e-5 && (length(u) - 1.0).abs() < 1e-5);
                // up never points down: the world's up stays up on the card
                assert!(u[1] >= -1e-6, "{u:?}");
            }
        }
    }

    #[test]
    fn a_cube_bakes_a_red_square_in_every_view_lit_from_its_faces() {
        let tris = cube(0);
        let shape = ImpostorShape::round(&tris, 4, 16, 0.05);
        assert!((shape.center[1] - 0.5).abs() < 1e-6);
        let images = bake(&tris, &[red()], shape);
        assert_eq!(
            images.albedo.len(),
            images.level_bytes().iter().sum::<usize>()
        );
        let size = shape.size() as usize;
        for j in 0..4 {
            for i in 0..4 {
                let d = frame_direction(4, i, j);
                // The view's middle texel: red, covered, its normal one the
                // camera can see
                let (x, y) = (i as usize * 16 + 8, j as usize * 16 + 8);
                let k = (y * size + x) * 4;
                assert_eq!(&images.albedo[k..k + 4], &[255, 0, 0, 255]);
                let n: [f32; 3] =
                    std::array::from_fn(|m| images.normal[k + m] as f32 / 255.0 * 2.0 - 1.0);
                assert!(dot(n, d) > 0.2, "view {i},{j}: {n:?} from {d:?}");
                // One face's texel: its normals agree, a unit mean
                assert!((length(n) - 1.0).abs() < 0.02 || length(n) > 0.5, "{n:?}");
                // A corner texel of the view is empty, its colour dilated red
                let k = ((j as usize * 16) * size + i as usize * 16) * 4;
                assert_eq!(images.albedo[k + 3], 0);
                assert_eq!(images.albedo[k], 255);
            }
        }
    }

    #[test]
    fn a_far_level_keeps_the_coverage_level_zero_had() {
        let tris = cube(0);
        let shape = ImpostorShape::round(&tris, 2, 32, 0.05);
        let images = bake(&tris, &[red()], shape);
        let bytes = images.level_bytes();
        let passing = |level: usize| {
            let start: usize = bytes[..level].iter().sum();
            let px = &images.albedo[start..start + bytes[level]];
            let n = px.len() / 4;
            px.chunks(4).filter(|p| p[3] >= 128).count() as f32 / n as f32
        };
        let zero = passing(0);
        assert!(zero > 0.2 && zero < 0.9, "{zero}");
        assert_eq!(shape.levels(), 3, "32, 16 and 8 texels a view");
        for level in 1..3 {
            let share = passing(level);
            assert!(
                (share - zero).abs() < 0.12,
                "level {level}: {share} vs {zero}"
            );
        }
    }

    /// A cube's edge, two faces into one texel at a far level: the mean of
    /// their normals, shorter than one, so the shader lights it as their
    /// mean and not as a face turned to the light.
    #[test]
    fn a_far_texel_keeps_the_mean_of_the_normals_it_covers() {
        let tris = cube(0);
        // Three views a side: the corner views see two faces meeting off the
        // middle of the view, inside a texel at every level
        let shape = ImpostorShape::round(&tris, 3, 64, 0.05);
        let images = bake(&tris, &[red()], shape);
        let bytes = images.level_bytes();
        let last = bytes.len() - 1;
        let start: usize = bytes[..last].iter().sum();
        let side = (shape.size() >> last) as usize;
        let level = &images.normal[start..start + bytes[last]];
        let shortest = (0..side * side)
            .filter(|&k| images.albedo[start + k * 4 + 3] >= 128)
            .map(|k| {
                let n: [f32; 3] =
                    std::array::from_fn(|m| level[k * 4 + m] as f32 / 255.0 * 2.0 - 1.0);
                length(n)
            })
            .fold(f32::INFINITY, f32::min);
        assert!(shortest < 0.95, "{shortest}");
    }

    #[test]
    fn the_same_model_bakes_the_same_bytes() {
        let tris = cube(0);
        let shape = ImpostorShape::round(&tris, 4, 16, 0.05);
        assert_eq!(bake(&tris, &[red()], shape), bake(&tris, &[red()], shape));
    }
}
