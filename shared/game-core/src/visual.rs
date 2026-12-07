//! Deterministic visual choices for the map: which texture variant, rotation and props a tile gets.
//!
//! Everything is a pure function of `(world_seed, q, r, ...)`, so every client draws the same map and
//! repeated textures are broken up without any stored state. No rendering types live here.

/// splitmix64 finaliser: a good 64-bit mixer for hashing coordinates.
#[must_use]
pub fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Stable hash of a tile and a purpose (`salt`), so different decisions are independent.
#[must_use]
pub fn tile_hash(seed: i64, q: i32, r: i32, salt: u64) -> u64 {
    let a = mix(seed as u64 ^ salt.wrapping_mul(0xD6E8_FEB8_6659_FD93));
    let b = mix(a ^ (q as u32 as u64) << 32 ^ (r as u32 as u64));
    mix(b ^ salt)
}

/// A uniform value in `[0, 1)` from a hash.
#[must_use]
pub fn unit(hash: u64) -> f32 {
    (hash >> 40) as f32 / (1u64 << 24) as f32
}

/// How a terrain texture is placed on one tile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainLook {
    pub variant: usize,
    /// Quarter-turns of the texture; 0 only when the terrain has a direction (farmland rows).
    pub quarter_turns: u8,
    pub flip: bool,
    /// Where in the (tileable) texture this tile starts, `[0, 1)` each, so neighbours of the same
    /// terrain show different parts of it instead of repeating one picture.
    pub offset: (f32, f32),
}

/// Choose the look of a tile. `rotate = false` keeps directional textures (farmland) upright and only
/// allows a half turn.
#[must_use]
pub fn terrain_look(seed: i64, q: i32, r: i32, variants: usize, rotate: bool) -> TerrainLook {
    let h = tile_hash(seed, q, r, 0x7E44);
    let variant = if variants == 0 {
        0
    } else {
        (h % variants as u64) as usize
    };
    let quarter_turns = if rotate {
        ((h >> 8) % 4) as u8
    } else {
        (((h >> 8) % 2) * 2) as u8
    };
    TerrainLook {
        variant,
        quarter_turns,
        flip: rotate && (h >> 12) & 1 == 1,
        offset: (
            unit(tile_hash(seed, q, r, 0x0FF1)),
            unit(tile_hash(seed, q, r, 0x0FF2)),
        ),
    }
}

/// One prop placed on a tile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PropPlacement {
    /// Index into the caller's list of candidate sprites for the terrain.
    pub choice: usize,
    /// Offset from the tile centre in fractions of the hex radius, within the hex.
    pub dx: f32,
    pub dy: f32,
    pub mirror: bool,
    /// Slight size variation, 0.85-1.15.
    pub scale: f32,
}

/// Props for a tile: `density` is the expected number per tile (0..=3 recommended); the result has at
/// most `max` entries. Props are kept inside the hex (radius 0.7) and away from each other.
#[must_use]
pub fn props_for_tile(
    seed: i64,
    q: i32,
    r: i32,
    candidates: usize,
    density: f32,
    max: usize,
) -> Vec<PropPlacement> {
    if candidates == 0 || max == 0 || density <= 0.0 {
        return Vec::new();
    }
    let h = tile_hash(seed, q, r, 0x980F);
    // Expected count: floor(density) plus one more with probability fract(density).
    let mut count = density.floor() as usize;
    if unit(h) < density.fract() {
        count += 1;
    }
    count = count.min(max);
    let mut placed: Vec<PropPlacement> = Vec::new();
    for i in 0..count {
        for attempt in 0..8u64 {
            let g = tile_hash(seed, q, r, 0x1000 + (i as u64) * 16 + attempt);
            let angle = unit(g) * std::f32::consts::TAU;
            let radius = 0.7 * unit(mix(g)).sqrt();
            let (dx, dy) = (radius * angle.cos(), radius * angle.sin());
            if placed.iter().all(|p| (p.dx - dx).hypot(p.dy - dy) > 0.38) {
                placed.push(PropPlacement {
                    choice: (mix(g ^ 0xC0FF) % candidates as u64) as usize,
                    dx,
                    dy,
                    mirror: (g >> 9) & 1 == 1,
                    scale: 0.85 + 0.3 * unit(mix(g ^ 0x5CA1E)),
                });
                break;
            }
        }
    }
    placed
}

/// Smooth value noise in `[-1, 1]`: deterministic, continuous, no stored data. `x`/`y` are in noise
/// cells (one lattice step per unit).
#[must_use]
pub fn value_noise(seed: i64, x: f32, y: f32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
    let corner =
        |ix: f32, iy: f32| unit(tile_hash(seed, ix as i32, iy as i32, 0x9015E)) * 2.0 - 1.0;
    let (sx, sy) = (smooth(fx), smooth(fy));
    let top = corner(x0, y0) * (1.0 - sx) + corner(x0 + 1.0, y0) * sx;
    let bottom = corner(x0, y0 + 1.0) * (1.0 - sx) + corner(x0 + 1.0, y0 + 1.0) * sx;
    top * (1.0 - sy) + bottom * sy
}

/// Blend weights for terrains whose tile centres are at the given distances from a point (the tile the
/// point is in first, then its neighbours). A softmax over distance: far from every border the nearest
/// centre gets almost all the weight; on a border the two tiles split it evenly; in between it fades over
/// a band whose width is set by `softness` (same unit as the distances). Callers add noise to the
/// distances first to make the border organic.
#[must_use]
pub fn blend_weights<const N: usize>(distances: [f32; N], softness: f32) -> [f32; N] {
    let nearest = distances.iter().copied().fold(f32::INFINITY, f32::min);
    let mut weights = distances.map(|d| (-(d - nearest) / softness.max(1e-3)).exp());
    let total: f32 = weights.iter().sum();
    for w in &mut weights {
        *w /= total;
    }
    weights
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_deterministic_and_independent_per_tile() {
        assert_eq!(
            terrain_look(42, 3, -7, 3, true),
            terrain_look(42, 3, -7, 3, true)
        );
        assert_ne!(
            terrain_look(42, 3, -7, 3, true),
            terrain_look(43, 3, -7, 3, true),
            "the seed matters"
        );
        let looks: Vec<_> = (0..200).map(|q| terrain_look(42, q, 5, 3, true)).collect();
        for v in 0..3 {
            assert!(
                looks.iter().any(|l| l.variant == v),
                "every variant is used"
            );
        }
        for t in 0..4 {
            assert!(
                looks.iter().any(|l| l.quarter_turns == t),
                "every rotation is used"
            );
        }
    }

    #[test]
    fn neighbouring_tiles_rarely_look_identical() {
        // The point of all this: break up visible repetition. Count identical (variant, turns, flip)
        // among horizontal neighbours.
        let same = (0..400)
            .filter(|q| {
                let a = terrain_look(7, *q, 0, 3, true);
                let b = terrain_look(7, q + 1, 0, 3, true);
                (a.variant, a.quarter_turns, a.flip) == (b.variant, b.quarter_turns, b.flip)
            })
            .count();
        assert!(
            same < 400 / 12,
            "{same} of 400 neighbouring pairs identical (expected about 1/24)"
        );
    }

    #[test]
    fn directional_terrain_is_never_turned_sideways() {
        for q in 0..300 {
            let look = terrain_look(1, q, 2, 2, false);
            assert!(look.quarter_turns == 0 || look.quarter_turns == 2);
            assert!(!look.flip);
        }
    }

    #[test]
    fn props_stay_inside_the_hex_spaced_out_and_bounded() {
        let mut total = 0;
        for q in -20..20 {
            for r in -20..20 {
                let props = props_for_tile(9, q, r, 5, 1.6, 3);
                assert!(props.len() <= 3);
                total += props.len();
                for p in &props {
                    assert!(p.dx.hypot(p.dy) <= 0.7001);
                    assert!(p.choice < 5 && (0.85..=1.15).contains(&p.scale));
                }
                for (i, a) in props.iter().enumerate() {
                    for b in &props[i + 1..] {
                        assert!((a.dx - b.dx).hypot(a.dy - b.dy) > 0.38);
                    }
                }
            }
        }
        let mean = total as f32 / 1600.0;
        assert!(
            (1.2..=1.8).contains(&mean),
            "mean props per tile {mean}, expected about 1.6"
        );
        assert!(props_for_tile(9, 0, 0, 0, 2.0, 3).is_empty());
        assert!(props_for_tile(9, 0, 0, 5, 0.0, 3).is_empty());
    }

    #[test]
    fn noise_is_bounded_deterministic_and_continuous() {
        let mut max_step = 0.0_f32;
        for i in 0..2000 {
            let (x, y) = (i as f32 * 0.037, i as f32 * 0.021);
            let n = value_noise(5, x, y);
            assert!((-1.0..=1.0).contains(&n));
            assert_eq!(n, value_noise(5, x, y));
            max_step = max_step.max((value_noise(5, x + 0.01, y) - n).abs());
        }
        assert!(
            max_step < 0.05,
            "noise jumps by {max_step} over a 0.01 step"
        );
        assert_ne!(value_noise(5, 1.3, 2.7), value_noise(6, 1.3, 2.7));
    }

    #[test]
    fn blend_weights_split_evenly_on_a_border_and_favour_the_nearest_elsewhere() {
        let on_border = blend_weights([10.0, 10.0, 30.0, 30.0], 4.0);
        assert!((on_border[0] - on_border[1]).abs() < 1e-6);
        assert!((on_border.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        let inside = blend_weights([2.0, 20.0, 30.0], 4.0);
        assert!(
            inside[0] > 0.98,
            "deep inside a tile only its own terrain shows: {inside:?}"
        );
        let near = blend_weights([9.0, 11.0], 4.0);
        assert!(
            near[0] > near[1] && near[1] > 0.3,
            "close to a border both show: {near:?}"
        );
    }
}
