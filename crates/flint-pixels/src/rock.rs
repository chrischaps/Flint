//! The textures terrain rock is drawn with (#2281): a face of bedded rock,
//! its colour and its normal map, made texel by texel on the CPU. They
//! live here for the reason the crate does: a million texels a map, every
//! one a dozen noise reads, is a few seconds unoptimized and a tenth of
//! one optimized.
//!
//! Both maps tile both ways, so a wall of any size is one texture. The rock is
//! a stack of beds down its height (`v`): beds of their own thickness,
//! tone and hardness (a soft bed weathers back behind the hard ones
//! either side), parted by a groove that wanders a little along the face;
//! each bed broken by its own joints, cracks across it that stop at its
//! partings; a grain over all of it; and here and there a patch of
//! lichen. Its colour is a multiplier, the rule's colour the rest, and
//! [`RockFace::mean`] is what it averages to, so a rule's colour can stay
//! the colour its rock reads from afar. Its normal map is the same
//! relief's slopes, `x` along `+u`, `y` along `+v`.
//!
//! Every value is drawn from fixed seeds: the same bytes on every machine.

/// Texels a side of the rock's maps.
pub const ROCK_TEXELS: u32 = 1024;
/// Metres a side of the rock's maps cover at `strata = 1` (the rule's key):
/// 1.6 cm a texel, beds 0.25 to 2.2 m thick.
pub const ROCK_METRES: f32 = 16.0;

/// The rock's maps, RGBA8 rows of [`ROCK_TEXELS`] texels from `v = 0`.
pub struct RockFace {
    /// sRGB colour: a multiplier of the rule's colour.
    pub albedo: Vec<u8>,
    /// Linear normals, `(n + 1) / 2`, `+x` along `+u` and `+y` along `+v`.
    pub normal: Vec<u8>,
    /// The albedo's mean in linear light, each channel.
    pub mean: [f32; 3],
}

/// One bed of the rock: from `top` to `bottom` metres down the map.
struct Bed {
    top: f32,
    bottom: f32,
    /// Its colour's multiplier, and how warm (`+`) or cold its stone is.
    tone: f32,
    warm: f32,
    /// How far it has weathered back behind the beds either side, metres.
    recess: f32,
    /// How deep the parting over it is cut, 0 to 1: some beds part
    /// cleanly, some hardly.
    parting: f32,
    /// Its joints: how many across the map, and how far they lean (metres
    /// across a metre down).
    joints: u32,
    lean: f32,
    seed: u32,
}

/// The beds of the map, top to bottom, ending exactly at [`ROCK_METRES`].
fn beds() -> Vec<Bed> {
    let mut draw = Draw(0x5EDD_1A7E);
    let mut beds = Vec::new();
    let mut top = 0.0f32;
    while top < ROCK_METRES {
        // Mostly thin beds, now and then a thick one
        let mut thick = 0.25 + 1.95 * draw.unit().powf(1.7);
        if ROCK_METRES - (top + thick) < 0.35 {
            thick = ROCK_METRES - top;
        }
        let soft = draw.unit();
        beds.push(Bed {
            top,
            bottom: top + thick,
            tone: 0.68 + 0.32 * draw.unit(),
            warm: 2.0 * draw.unit() - 1.0,
            recess: if soft > 0.6 {
                0.03 + 0.06 * draw.unit()
            } else {
                0.0
            },
            parting: 0.15 + 0.85 * draw.unit().powf(0.7),
            joints: ((ROCK_METRES / (1.6 + 3.4 * draw.unit())).round() as u32).max(2),
            lean: 0.25 * (draw.unit() - 0.5),
            seed: (draw.unit() * 1e6) as u32,
        });
        top += thick;
    }
    beds
}

/// The rock's maps. About 0.14 s (optimized, rows over 16 cores; the web
/// makes them in turn); call it once and upload what it gives.
pub fn rock_face() -> RockFace {
    let n = ROCK_TEXELS as usize;
    let texel = ROCK_METRES / n as f32;
    let beds = beds();
    // How far the partings wander down the face at each column, metres
    let wander: Vec<f32> = (0..n)
        .map(|i| {
            let x = i as f32 / n as f32;
            0.35 * (fbm(x, 0.5, 4, 3, 11) - 0.5) + 0.08 * (fbm(x, 0.25, 32, 2, 12) - 0.5)
        })
        .collect();
    let mut height = vec![0.0f32; n * n];
    let mut colour = vec![[0.0f32; 3]; n * n];
    // A row at a time, each texel its own: the rows are shared out over the
    // cores, so the maps are the same bytes however many there are
    let row = |j: usize, height: &mut [f32], colour: &mut [[f32; 3]]| {
        for i in 0..n {
            let (x, y) = (i as f32 * texel, j as f32 * texel);
            let (u, v) = (i as f32 / n as f32, j as f32 / n as f32);
            // Which bed: the partings are wavy, the same wave for every one
            let yb = (y + wander[i]).rem_euclid(ROCK_METRES);
            let b = beds
                .partition_point(|bed| bed.bottom <= yb)
                .min(beds.len() - 1);
            let bed = &beds[b];
            let thick = bed.bottom - bed.top;
            let s = (yb - bed.top) / thick;
            // A bed bulges a little between its partings, which are grooves
            // as deep as each is cut
            let below = &beds[(b + 1) % beds.len()];
            let groove =
                |d: f32, strength: f32| strength * (-(d / (0.015 + 0.02 * strength)).powi(2)).exp();
            let parting =
                groove(yb - bed.top, bed.parting).max(groove(bed.bottom - yb, below.parting));
            let mut h = -bed.recess + 0.03 * (1.0 - (2.0 * s - 1.0).powi(2)) - 0.05 * parting;
            // Its joints: cracks across it, each at its own place and lean,
            // wandering, and only some of the places it could have one
            let wobble = 0.15 * (fbm(u, v, 24, 2, 13) - 0.5);
            let across = (x + wobble - bed.lean * (yb - bed.top)).rem_euclid(ROCK_METRES);
            let spacing = ROCK_METRES / bed.joints as f32;
            let k = (across / spacing).floor() as i32;
            let mut joint = 0.0f32;
            for kk in k - 1..=k + 1 {
                let kw = kk.rem_euclid(bed.joints as i32) as u32;
                if hash(kw, b as u32, bed.seed) > 0.45 {
                    continue;
                }
                let at = (kk as f32 + 0.5 + 0.6 * (hash(kw, 7, bed.seed) - 0.5)) * spacing;
                let width = 0.006 + 0.012 * hash(kw, 9, bed.seed);
                let d = (across - at).abs();
                joint = joint.max((-(d / width).powi(2)).exp());
            }
            h -= 0.035 * joint;
            // Lumps, then grain
            let lumps = fbm(u, v, 8, 3, 21);
            let grain = fbm(u, v, 64, 4, 22);
            h += 0.06 * (lumps - 0.5) + 0.012 * (grain - 0.5);
            height[i] = h;

            // Colour: the bed's stone (darker where it has weathered back),
            // mottled, stained across the beds, darker in its cracks, with
            // streaks run down the face, and lichen here and there
            let mottle = fbm(u, v, 16, 3, 31);
            let stain = fbm(u, v, 2, 3, 33);
            let streak = fbm_xy(u, v, [48, 2], 2, 32);
            let crack = (0.8 * parting).max(0.6 * joint);
            let mut a = bed.tone * (1.0 - 3.0 * bed.recess) * (0.86 + 0.28 * mottle);
            a *= (0.82 + 0.36 * stain) * (1.0 - 0.45 * crack);
            a *= 1.0 - 0.18 * smooth(0.55, 0.8, streak);
            let mut c = [a * (1.0 + 0.05 * bed.warm), a, a * (1.0 - 0.06 * bed.warm)];
            let lichen = fbm(u, v, 48, 3, 41) * (1.0 - crack);
            let patch = smooth(0.73, 0.8, lichen);
            if patch > 0.0 {
                let kind = fbm(u, v, 6, 1, 42);
                let tint = if kind > 0.5 {
                    [0.98, 1.02, 0.84] // grey-green
                } else {
                    [1.08, 0.9, 0.74] // rust
                };
                let pale = 0.85 + 0.25 * a;
                for (ch, t) in c.iter_mut().zip(tint) {
                    *ch += (pale * t - *ch) * patch * 0.6;
                }
            }
            colour[i] = c;
        }
    };
    rows(n, &mut height, &mut colour, &row);
    // Brightest at 1, so a byte holds it
    let most = colour
        .iter()
        .flat_map(|c| c.iter().copied())
        .fold(0.0f32, f32::max)
        .max(1e-6);
    // sRGB through two tables: a byte's linear value, and where each byte
    // starts in linear light (a powf a channel was most of the time here)
    let linear: Vec<f32> = (0..=255u8).map(from_srgb_byte).collect();
    let starts: Vec<f32> = (1..=255u32)
        .map(|b| srgb_to_linear((b as f32 - 0.5) / 255.0))
        .collect();
    let mut albedo = Vec::with_capacity(n * n * 4);
    let mut sum = [0.0f64; 3];
    for c in &colour {
        for k in 0..3 {
            let byte = starts.partition_point(|&s| s <= c[k] / most) as u8;
            sum[k] += linear[byte as usize] as f64;
            albedo.push(byte);
        }
        albedo.push(255);
    }
    let count = (n * n) as f64;
    let mean = sum.map(|s| (s / count) as f32);
    let mut normal = Vec::with_capacity(n * n * 4);
    for j in 0..n {
        for i in 0..n {
            let h = |di: isize, dj: isize| {
                let ii = (i as isize + di).rem_euclid(n as isize) as usize;
                let jj = (j as isize + dj).rem_euclid(n as isize) as usize;
                height[jj * n + ii]
            };
            let dx = (h(1, 0) - h(-1, 0)) / (2.0 * texel);
            let dy = (h(0, 1) - h(0, -1)) / (2.0 * texel);
            let len = (dx * dx + dy * dy + 1.0).sqrt();
            for v in [-dx / len, -dy / len, 1.0 / len] {
                normal.push(((v * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8);
            }
            normal.push(255);
        }
    }
    RockFace {
        albedo,
        normal,
        mean,
    }
}

/// `row(j, ..)` for every row of the two maps, `n` texels a row: on every
/// core natively, in turn on the web (no threads there).
fn rows<F>(n: usize, height: &mut [f32], colour: &mut [[f32; 3]], row: &F)
where
    F: Fn(usize, &mut [f32], &mut [[f32; 3]]) + Sync,
{
    #[cfg(not(target_arch = "wasm32"))]
    {
        let cores = std::thread::available_parallelism()
            .map_or(1, |c| c.get())
            .clamp(1, 16);
        let per = n.div_ceil(cores);
        std::thread::scope(|scope| {
            for (k, (hs, cs)) in height
                .chunks_mut(per * n)
                .zip(colour.chunks_mut(per * n))
                .enumerate()
            {
                scope.spawn(move || {
                    for (r, (h, c)) in hs.chunks_mut(n).zip(cs.chunks_mut(n)).enumerate() {
                        row(k * per + r, h, c);
                    }
                });
            }
        });
    }
    #[cfg(target_arch = "wasm32")]
    for (j, (h, c)) in height.chunks_mut(n).zip(colour.chunks_mut(n)).enumerate() {
        row(j, h, c);
    }
}

/// Value noise over the unit square, `cells` a side, repeating at its
/// edges, `octaves` of it each twice as fine at half the weight, 0 to 1.
fn fbm(u: f32, v: f32, cells: u32, octaves: u32, seed: u32) -> f32 {
    fbm_xy(u, v, [cells, cells], octaves, seed)
}

/// [`fbm`] with `cells` across and down apart: a streak is long one way.
fn fbm_xy(u: f32, v: f32, cells: [u32; 2], octaves: u32, seed: u32) -> f32 {
    let mut sum = 0.0;
    let mut weight = 1.0;
    let mut total = 0.0;
    let mut cells = cells;
    for o in 0..octaves {
        sum += weight * value(u, v, cells, seed.wrapping_mul(31).wrapping_add(o));
        total += weight;
        weight *= 0.5;
        cells = [cells[0] * 2, cells[1] * 2];
    }
    sum / total
}

fn value(u: f32, v: f32, [cu, cv]: [u32; 2], seed: u32) -> f32 {
    let (x, y) = (u.rem_euclid(1.0) * cu as f32, v.rem_euclid(1.0) * cv as f32);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (fade(x - x0), fade(y - y0));
    let (x0, y0) = (x0 as u32 % cu, y0 as u32 % cv);
    let (x1, y1) = ((x0 + 1) % cu, (y0 + 1) % cv);
    let top = lerp(hash(x0, y0, seed), hash(x1, y0, seed), fx);
    let bottom = lerp(hash(x0, y1, seed), hash(x1, y1, seed), fx);
    lerp(top, bottom, fy)
}

fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 0 to 1 from a lattice point and a seed.
fn hash(x: u32, y: u32, seed: u32) -> f32 {
    let mut h =
        x.wrapping_mul(0x8DA6_B343) ^ y.wrapping_mul(0xD816_3841) ^ seed.wrapping_mul(0xCB1A_B31F);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// SplitMix64.
struct Draw(u64);

impl Draw {
    fn unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }
}

fn from_srgb_byte(byte: u8) -> f32 {
    srgb_to_linear(byte as f32 / 255.0)
}

fn srgb_to_linear(s: f32) -> f32 {
    if s <= 0.040_45 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_beds_fill_the_map_and_its_maps_tile() {
        let beds = beds();
        assert_eq!(beds[0].top, 0.0);
        assert_eq!(beds.last().map(|b| b.bottom), Some(ROCK_METRES));
        for pair in beds.windows(2) {
            assert_eq!(pair[0].bottom, pair[1].top);
            assert!(pair[0].bottom - pair[0].top >= 0.25);
        }
        // Value noise repeats at the unit square's edges
        for k in 0..16 {
            let t = k as f32 / 16.0 + 0.013;
            assert!((fbm(0.0, t, 8, 3, 1) - fbm(1.0, t, 8, 3, 1)).abs() < 1e-5);
            assert!((fbm(t, 0.0, 8, 3, 1) - fbm(t, 1.0, 8, 3, 1)).abs() < 1e-5);
        }
    }

    #[test]
    fn the_rock_face_is_the_same_every_time_and_reads_as_bedded() {
        let face = rock_face();
        let n = ROCK_TEXELS as usize;
        assert_eq!(face.albedo.len(), n * n * 4);
        assert_eq!(face.normal.len(), n * n * 4);
        assert_eq!(face.albedo, rock_face().albedo);
        // The mean is a fair multiplier: not near black, not over 1
        for m in face.mean {
            assert!(m > 0.25 && m < 1.0, "mean {m}");
        }
        // Along a row, the stone changes less than down a column: beds
        let luma = |i: usize, j: usize| face.albedo[(j * n + i) * 4 + 1] as f32;
        let (mut along, mut down) = (0.0, 0.0);
        for k in (0..n - 8).step_by(7) {
            along += (luma(k, 300) - luma(k + 8, 300)).abs();
            down += (luma(300, k) - luma(300, k + 8)).abs();
        }
        assert!(down > along, "down {down}, along {along}");
    }
}
