//! The rock's noise: value noise on an integer lattice and its sum over
//! octaves. Written here, a few dozen lines, so the cave depends on the
//! kernel alone and a seed draws the same wall on every machine: no float
//! is read from a table and every lattice value is an integer hash.

/// A lattice point's value in [-1, 1].
fn lattice(x: i32, y: i32, z: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1)
        ^ (y as u32).wrapping_mul(0x85EB_CA77)
        ^ (z as u32).wrapping_mul(0xC2B2_AE3D)
        ^ seed.wrapping_mul(0x27D4_EB2F);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h >> 8) as f32 * (2.0 / 16_777_215.0) - 1.0
}

/// A hash of three integers and a seed as a float in [0, 1): the scatter's
/// dice.
pub fn dice(a: i32, b: i32, c: i32, seed: u32) -> f32 {
    lattice(a, b, c, seed) * 0.5 + 0.5
}

/// Smooth value noise at `p`, in [-1, 1], one wave a unit.
pub fn value3(p: [f32; 3], seed: u32) -> f32 {
    let f = [p[0].floor(), p[1].floor(), p[2].floor()];
    let (x, y, z) = (f[0] as i32, f[1] as i32, f[2] as i32);
    let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (u, v, w) = (fade(p[0] - f[0]), fade(p[1] - f[1]), fade(p[2] - f[2]));
    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let at = |dx: i32, dy: i32, dz: i32| lattice(x + dx, y + dy, z + dz, seed);
    mix(
        mix(
            mix(at(0, 0, 0), at(1, 0, 0), u),
            mix(at(0, 1, 0), at(1, 1, 0), u),
            v,
        ),
        mix(
            mix(at(0, 0, 1), at(1, 0, 1), u),
            mix(at(0, 1, 1), at(1, 1, 1), u),
            v,
        ),
        w,
    )
}

/// `octaves` of [`value3`], each twice as fine and half as strong, scaled
/// to stay within [-1, 1].
pub fn fbm3(p: [f32; 3], seed: u32, octaves: u32) -> f32 {
    let (mut sum, mut amp, mut norm, mut f) = (0.0, 1.0, 0.0, 1.0);
    for o in 0..octaves {
        sum += amp * value3([p[0] * f, p[1] * f, p[2] * f], seed.wrapping_add(o * 131));
        norm += amp;
        amp *= 0.5;
        f *= 2.03;
    }
    if norm > 0.0 {
        sum / norm
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_noise_is_bounded_and_the_same_every_call() {
        let mut lo = f32::MAX;
        let mut hi = f32::MIN;
        for i in 0..4000 {
            let p = [i as f32 * 0.173, i as f32 * 0.091 - 40.0, i as f32 * 0.057];
            let v = fbm3(p, 9, 4);
            assert_eq!(v, fbm3(p, 9, 4));
            lo = lo.min(v);
            hi = hi.max(v);
        }
        assert!(lo >= -1.0 && hi <= 1.0, "{lo}..{hi}");
        assert!(hi - lo > 0.8, "noise that barely moves: {lo}..{hi}");
    }
}
