//! A model file made into its impostor atlas (#1892): its meshes read
//! through flint-import, drawn from every view by `flint_pixels::impostor`,
//! and kept on the disk by the file's bytes, so a forest's second load
//! reads the atlas back instead of drawing 64 views again.

use flint_pixels::impostor::{
    bake, BakeMaterial, BakeTexture, BakeTriangle, ImpostorImages, ImpostorShape,
};
use std::path::{Path, PathBuf};

/// Views along each side of the hemi-octahedral grid: 64 in all, about 13
/// degrees apart round the horizon.
pub const FRAMES: u32 = 8;

/// Texels along a view's side: a 1024-texel atlas, about a texel a
/// centimetre for a 6 m pine (a tree 300 m off is some 80 pixels tall at
/// 1080p, so the card is never magnified much).
pub const CELL: u32 = 128;

/// The empty border round the model in each view, as a share of its reach.
pub const MARGIN: f32 = 0.04;

/// Bump when a bake's bytes change for the same model.
pub const BAKE_REVISION: u32 = 3;

/// The cache's file extension, beside the terrain's `.terrain-maps`.
const CACHE_EXTENSION: &str = "impostor";

/// The most atlases kept on the disk.
const DISK_ATLASES: usize = 16;

/// A model's impostor: its atlas, and the metal and roughness of the
/// material most of its triangles wear, which the cards are lit with.
#[derive(Clone, Debug, PartialEq)]
pub struct Atlas {
    pub images: ImpostorImages,
    pub metallic: f32,
    pub roughness: f32,
}

/// The atlas of the model file at `path`: from the cache in `cache` when
/// there, else baked (and kept there). The error says why it can't be.
pub fn atlas_of(path: &Path, cache: Option<&Path>) -> Result<Atlas, String> {
    let bytes = flint_core::vfs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let key = cache_key(&bytes);
    if let Some(hit) = cache.and_then(|dir| read_cached(dir, key)) {
        return Ok(hit);
    }
    let images = bake_file(path)?;
    if let Some(dir) = cache {
        write_cached(dir, key, &images);
    }
    Ok(images)
}

/// The model's bytes, the layout and the revision.
fn cache_key(bytes: &[u8]) -> u64 {
    let mut h = flint_pixels::fingerprint(bytes);
    for v in [FRAMES, CELL, BAKE_REVISION, MARGIN.to_bits()] {
        h ^= v as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Bake the model at `path`: its finest level of detail (a mesh whose
/// `flint_lod` band starts past 0 is a coarser level, left out), every
/// node's meshes where its transforms put them.
pub fn bake_file(path: &Path) -> Result<Atlas, String> {
    flint_core::scope!("impostor::bake", path);
    let model = flint_import::import_gltf(path).map_err(|e| e.to_string())?;
    let (triangles, materials) = triangles_of(&model);
    if triangles.is_empty() {
        return Err(format!("{} has no triangles to bake", path.display()));
    }
    let shape = ImpostorShape::round(&triangles, FRAMES, CELL, MARGIN);
    // The material most triangles wear
    let mut counts = vec![0usize; materials.len()];
    for t in &triangles {
        counts[t.material] += 1;
    }
    let most = (0..counts.len()).max_by_key(|&m| (counts[m], usize::MAX - m));
    let (metallic, roughness) = most
        .and_then(|m| model.materials.get(m))
        .map_or((0.0, 0.9), |m| (m.metallic, m.roughness));
    Ok(Atlas {
        images: bake(&triangles, &materials, shape),
        metallic,
        roughness,
    })
}

/// The model's triangles in its own space and the materials they name.
pub fn triangles_of(model: &flint_import::ImportResult) -> (Vec<BakeTriangle>, Vec<BakeMaterial>) {
    let materials: Vec<BakeMaterial> = model
        .materials
        .iter()
        .map(|m| BakeMaterial {
            base_color: m.base_color,
            texture: m.base_color_texture.as_ref().and_then(|name| {
                let t = model.textures.iter().find(|t| &t.name == name)?;
                Some(BakeTexture {
                    width: t.width,
                    height: t.height,
                    rgba: flint_pixels::to_rgba8(&t.data, &t.format, t.width, t.height),
                })
            }),
            cutoff: match m.alpha_mode {
                flint_import::AlphaMode::Opaque => None,
                flint_import::AlphaMode::Mask => Some(m.alpha_cutoff),
                flint_import::AlphaMode::Blend => Some(0.5),
            },
            double_sided: m.double_sided,
        })
        .collect();
    // The default material for a mesh that names none: white
    let fallback = materials.len();
    let mut all_materials = materials;
    all_materials.push(BakeMaterial {
        base_color: [1.0; 4],
        texture: None,
        cutoff: None,
        double_sided: false,
    });

    // Each mesh's place: the product of its nodes' transforms from a root;
    // a mesh no node names, as it is
    let mut placed: Vec<Option<[[f32; 4]; 4]>> = vec![None; model.meshes.len()];
    let mut stack: Vec<(usize, [[f32; 4]; 4])> =
        model.root_nodes.iter().map(|&r| (r, IDENTITY)).collect();
    let mut guard = 0;
    while let Some((n, parent)) = stack.pop() {
        guard += 1;
        if guard > 100_000 {
            break;
        }
        let Some(node) = model.nodes.get(n) else {
            continue;
        };
        let m = mul(&parent, &node_matrix(node));
        for &mesh in &node.mesh_primitive_indices {
            if let Some(slot) = placed.get_mut(mesh) {
                slot.get_or_insert(m);
            }
        }
        stack.extend(node.children.iter().map(|&c| (c, m)));
    }

    let mut triangles = Vec::new();
    for (index, mesh) in model.meshes.iter().enumerate() {
        if mesh.lod.is_some_and(|l| l.near > 0.0) {
            continue;
        }
        let m = placed[index].unwrap_or(IDENTITY);
        let material = mesh.material_index.unwrap_or(fallback).min(fallback);
        let point = |i: u32| -> Option<([f32; 3], [f32; 3], [f32; 2])> {
            let i = i as usize;
            let p = *mesh.positions.get(i)?;
            let n = mesh.normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]);
            let uv = mesh.uvs.get(i).copied().unwrap_or([0.0; 2]);
            Some((transform_point(&m, p), transform_normal(&m, n), uv))
        };
        let indices: Vec<u32> = if mesh.indices.is_empty() {
            (0..mesh.positions.len() as u32).collect()
        } else {
            mesh.indices.clone()
        };
        for tri in indices.as_chunks::<3>().0 {
            let (Some(a), Some(b), Some(c)) = (point(tri[0]), point(tri[1]), point(tri[2])) else {
                continue;
            };
            triangles.push(BakeTriangle {
                positions: [a.0, b.0, c.0],
                normals: [a.1, b.1, c.1],
                uvs: [a.2, b.2, c.2],
                material,
            });
        }
    }
    (triangles, all_materials)
}

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// A node's local matrix, column-major: translation x rotation x scale.
fn node_matrix(node: &flint_import::ImportedNode) -> [[f32; 4]; 4] {
    let [x, y, z, w] = node.rotation;
    let [sx, sy, sz] = node.scale;
    let r = [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y + z * w),
            2.0 * (x * z - y * w),
        ],
        [
            2.0 * (x * y - z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z + x * w),
        ],
        [
            2.0 * (x * z + y * w),
            2.0 * (y * z - x * w),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ];
    let t = node.translation;
    [
        [r[0][0] * sx, r[0][1] * sx, r[0][2] * sx, 0.0],
        [r[1][0] * sy, r[1][1] * sy, r[1][2] * sy, 0.0],
        [r[2][0] * sz, r[2][1] * sz, r[2][2] * sz, 0.0],
        [t[0], t[1], t[2], 1.0],
    ]
}

fn mul(a: &[[f32; 4]; 4], b: &[[f32; 4]; 4]) -> [[f32; 4]; 4] {
    std::array::from_fn(|c| std::array::from_fn(|r| (0..4).map(|k| a[k][r] * b[c][k]).sum()))
}

fn transform_point(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|r| m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r])
}

/// A normal through the matrix's 3x3 (its inverse transpose for a uniform
/// scale, which a tree's nodes have), renormalized.
fn transform_normal(m: &[[f32; 4]; 4], n: [f32; 3]) -> [f32; 3] {
    let v: [f32; 3] = std::array::from_fn(|r| m[0][r] * n[0] + m[1][r] * n[1] + m[2][r] * n[2]);
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 0.0 {
        v.map(|c| c / l)
    } else {
        [0.0, 1.0, 0.0]
    }
}

fn cache_file(dir: &Path, key: u64) -> PathBuf {
    dir.join(format!("{key:016x}.{CACHE_EXTENSION}"))
}

const MAGIC: &[u8; 8] = b"FLIMP\x02\0\0";

fn encode(atlas: &Atlas) -> Vec<u8> {
    let images = &atlas.images;
    let s = images.shape;
    let mut out = Vec::with_capacity(64 + images.albedo.len() * 2);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&s.frames.to_le_bytes());
    out.extend_from_slice(&s.cell.to_le_bytes());
    for c in s.center {
        out.extend_from_slice(&c.to_le_bytes());
    }
    out.extend_from_slice(&s.radius.to_le_bytes());
    for e in s.half_extent {
        out.extend_from_slice(&e.to_le_bytes());
    }
    out.extend_from_slice(&atlas.metallic.to_le_bytes());
    out.extend_from_slice(&atlas.roughness.to_le_bytes());
    out.extend_from_slice(&(images.albedo.len() as u64).to_le_bytes());
    out.extend_from_slice(&images.albedo);
    out.extend_from_slice(&images.normal);
    out
}

fn decode(bytes: &[u8]) -> Option<Atlas> {
    let rest = bytes.strip_prefix(MAGIC)?;
    let u32_at = |b: &[u8], i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let f32_at = |b: &[u8], i: usize| Some(f32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let frames = u32_at(rest, 0)?;
    let cell = u32_at(rest, 4)?;
    let center = [f32_at(rest, 8)?, f32_at(rest, 12)?, f32_at(rest, 16)?];
    let radius = f32_at(rest, 20)?;
    let half_extent = [f32_at(rest, 24)?, f32_at(rest, 28)?, f32_at(rest, 32)?];
    let metallic = f32_at(rest, 36)?;
    let roughness = f32_at(rest, 40)?;
    let len = u64::from_le_bytes(rest.get(44..52)?.try_into().ok()?) as usize;
    let body = rest.get(52..)?;
    if frames != FRAMES || cell != CELL || body.len() != len * 2 {
        return None;
    }
    let shape = ImpostorShape {
        frames,
        cell,
        center,
        radius,
        half_extent,
    };
    let images = ImpostorImages {
        shape,
        albedo: body[..len].to_vec(),
        normal: body[len..].to_vec(),
    };
    (images.level_bytes().iter().sum::<usize>() == len).then_some(Atlas {
        images,
        metallic,
        roughness,
    })
}

fn read_cached(dir: &Path, key: u64) -> Option<Atlas> {
    let bytes = flint_core::vfs::read(cache_file(dir, key)).ok()?;
    decode(&bytes)
}

/// Write beside the final name and rename into place, then keep the newest
/// [`DISK_ATLASES`]. A failure is a cache that didn't fill, nothing more.
#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::disallowed_methods)] // the engine's own cache folder on the disk, which no bundle holds
fn write_cached(dir: &Path, key: u64, images: &Atlas) {
    let path = cache_file(dir, key);
    let tmp = path.with_extension(format!("{CACHE_EXTENSION}.{}.tmp", std::process::id()));
    let written = std::fs::create_dir_all(dir)
        .and_then(|_| std::fs::write(&tmp, encode(images)))
        .and_then(|_| std::fs::rename(&tmp, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut kept: Vec<(web_time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == CACHE_EXTENSION))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if kept.len() > DISK_ATLASES {
        kept.sort();
        for (_, old) in &kept[..kept.len() - DISK_ATLASES] {
            if *old != path {
                let _ = std::fs::remove_file(old);
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn write_cached(_dir: &Path, _key: u64, _images: &Atlas) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn pine() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../tests/fixtures/scenes/models/pine.glb")
    }

    #[test]
    fn the_pine_bakes_green_needles_seen_from_its_side() {
        let atlas = bake_file(&pine()).unwrap();
        // The needles' material (more of the pine's triangles than the bark)
        assert_eq!(atlas.roughness, 0.85);
        let images = atlas.images;
        let s = images.shape;
        // Its bounds: about 3.1 m round a centre 3.1 m up
        assert!((s.center[1] - 3.1).abs() < 0.05, "{:?}", s.center);
        assert!(s.radius > 3.1 && s.radius < 3.6, "{}", s.radius);
        // A view from the horizon: its middle column is needles
        let size = s.size() as usize;
        let (i, j) = (0usize, 7usize);
        let x = i * CELL as usize + CELL as usize / 2;
        let y = j * CELL as usize + CELL as usize / 2;
        let k = (y * size + x) * 4;
        let px = &images.albedo[k..k + 4];
        assert_eq!(px[3], 255, "{px:?}");
        assert!(px[1] > px[0] && px[1] > px[2], "needles are green: {px:?}");
    }

    #[test]
    #[allow(clippy::disallowed_methods)] // a test's own temp folder
    fn an_atlas_round_trips_through_the_cache() {
        let dir = std::env::temp_dir().join(format!("flint-impostor-{}", std::process::id()));
        let first = atlas_of(&pine(), Some(&dir)).unwrap();
        let files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(files.len(), 1);
        let again = atlas_of(&pine(), Some(&dir)).unwrap();
        assert_eq!(first, again);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
