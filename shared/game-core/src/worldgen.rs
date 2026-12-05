//! Deterministic, chunk-independent world generation.
//!
//! Terrain is a pure function of `(seed, q, r)`. Chunks can therefore be
//! generated independently, in any order, on the server or on a client, and
//! always agree. Only the requested chunk is ever materialized in memory.

use tol_config::WorldConfig;
use tol_model::{AxialCoord, ChunkCoord, ResourceKind, TerrainType};

use crate::hex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileGeneration {
    pub terrain: TerrainType,
    pub resource: Option<ResourceKind>,
    pub richness: u8,
}

const SALT_ELEVATION: u64 = 0x1D8E_4BAC_2F00_0001;
const SALT_MOISTURE: u64 = 0x1D8E_4BAC_2F00_0002;
const SALT_TEMPERATURE: u64 = 0x1D8E_4BAC_2F00_0003;
const SALT_RESOURCE: u64 = 0x1D8E_4BAC_2F00_0004;
const SALT_RICHNESS: u64 = 0x1D8E_4BAC_2F00_0005;

#[must_use]
pub fn contains(config: &WorldConfig, coord: AxialCoord) -> bool {
    let (col, row) = hex::to_offset(coord);
    (0..config.width).contains(&col) && (0..config.height).contains(&row)
}

/// Generate one tile if it lies inside the configured world bounds.
#[must_use]
pub fn generate_tile(config: &WorldConfig, coord: AxialCoord) -> Option<TileGeneration> {
    if !contains(config, coord) {
        return None;
    }

    let seed = config.seed as u64;
    let terrain = classify_terrain(seed, coord);
    let resource = select_resource(seed, coord, terrain);
    let richness = if resource.is_some() {
        (hash_unit(seed, i64::from(coord.q), i64::from(coord.r), SALT_RICHNESS) * 5.0).floor() as u8
            + 1
    } else {
        0
    };

    Some(TileGeneration {
        terrain,
        resource,
        richness: richness.clamp(1, 5).min(if resource.is_some() { 5 } else { 0 }),
    })
}

/// Generate all in-bounds tiles for a chunk. Tile order is deterministic.
#[must_use]
pub fn generate_chunk(
    config: &WorldConfig,
    chunk: ChunkCoord,
) -> Vec<(AxialCoord, TileGeneration)> {
    let mut tiles = Vec::with_capacity((config.chunk_size * config.chunk_size) as usize);
    for coord in hex::chunk_tiles(chunk, config.chunk_size) {
        if let Some(tile) = generate_tile(config, coord) {
            tiles.push((coord, tile));
        }
    }
    tiles
}

fn classify_terrain(seed: u64, coord: AxialCoord) -> TerrainType {
    let elevation_value = elevation(seed, coord);
    if elevation_value < 0.255 {
        return TerrainType::Lake;
    }

    let moisture = fbm(seed, coord, 26.0, SALT_MOISTURE, 3);
    let temperature = fbm(seed, coord, 55.0, SALT_TEMPERATURE, 2);
    let touches_water = hex::neighbors(coord)
        .iter()
        .any(|neighbour| elevation(seed, *neighbour) < 0.255);

    if touches_water && elevation_value < 0.355 {
        return TerrainType::CoastalLand;
    }

    if (elevation_value - 0.355).abs() < 0.008 && moisture > 0.48 {
        return TerrainType::River;
    }

    if elevation_value > 0.805 {
        return TerrainType::Mountains;
    }

    if elevation_value > 0.665 {
        return TerrainType::Hills;
    }

    if moisture < 0.235 && temperature > 0.575 {
        return TerrainType::Desert;
    }

    if moisture > 0.785 && elevation_value < 0.43 {
        return TerrainType::Swamp;
    }

    if moisture > 0.715 && elevation_value < 0.56 {
        return TerrainType::FertileLand;
    }

    if moisture > 0.545 {
        return TerrainType::Forest;
    }

    TerrainType::Plains
}

fn select_resource(seed: u64, coord: AxialCoord, terrain: TerrainType) -> Option<ResourceKind> {
    let profile = terrain.resource_profile();
    let roll = hash_unit(
        seed,
        i64::from(coord.q),
        i64::from(coord.r),
        SALT_RESOURCE,
    );

    match (profile.primary, profile.secondary) {
        (Some(primary), Some(secondary)) => {
            if roll < 0.74 {
                Some(primary)
            } else if roll < 0.91 {
                Some(secondary)
            } else {
                None
            }
        }
        (Some(primary), None) => {
            if roll < 0.86 {
                Some(primary)
            } else {
                None
            }
        }
        (None, _) => None,
    }
}

fn elevation(seed: u64, coord: AxialCoord) -> f64 {
    fbm(seed, coord, 20.0, SALT_ELEVATION, 3)
}

fn fbm(seed: u64, coord: AxialCoord, scale: f64, salt: u64, octaves: u32) -> f64 {
    let (x, y) = hex::hex_to_pixel(coord, 1.0);
    let mut value = 0.0;
    let mut amplitude = 1.0;
    let mut frequency = 1.0;
    let mut total_amplitude = 0.0;

    for octave in 0..octaves {
        value += amplitude
            * value_noise(
                seed,
                f64::from(x) / scale * frequency,
                f64::from(y) / scale * frequency,
                salt ^ (u64::from(octave) << 32),
            );
        total_amplitude += amplitude;
        amplitude *= 0.5;
        frequency *= 2.0;
    }

    value / total_amplitude
}

fn value_noise(seed: u64, x: f64, y: f64, salt: u64) -> f64 {
    let x0 = x.floor();
    let y0 = y.floor();
    let tx = smoothstep(x - x0);
    let ty = smoothstep(y - y0);

    let x0 = x0 as i64;
    let y0 = y0 as i64;
    let v00 = hash_unit(seed, x0, y0, salt);
    let v10 = hash_unit(seed, x0 + 1, y0, salt);
    let v01 = hash_unit(seed, x0, y0 + 1, salt);
    let v11 = hash_unit(seed, x0 + 1, y0 + 1, salt);

    let top = lerp(v00, v10, tx);
    let bottom = lerp(v01, v11, tx);
    lerp(top, bottom, ty)
}

fn smoothstep(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn hash_unit(seed: u64, x: i64, y: i64, salt: u64) -> f64 {
    // 53 bits of mantissa keep the value exactly representable.
    (hash_u64(seed, x, y, salt) >> 11) as f64 / ((1_u64 << 53) as f64)
}

fn hash_u64(seed: u64, x: i64, y: i64, salt: u64) -> u64 {
    let mut h = seed
        ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (x as u64).wrapping_mul(0xD6E8_FEB8_6659_FD93)
        ^ (y as u64).wrapping_mul(0xA5A3_564E_27F8_862F);
    h = h.rotate_left(27);
    splitmix64(h)
}

fn splitmix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(seed: i64) -> WorldConfig {
        WorldConfig {
            seed,
            width: 128,
            height: 128,
            chunk_size: 16,
        }
    }

    #[test]
    fn generation_is_deterministic() {
        let config = config(7);
        for coord in hex::spiral(AxialCoord::new(0, 0), 12) {
            assert_eq!(
                generate_tile(&config, coord),
                generate_tile(&config, coord),
                "tile {coord:?}"
            );
        }
    }

    #[test]
    fn different_seeds_produce_different_worlds() {
        let a = config(1);
        let b = config(2);
        let mut differences = 0;
        for coord in hex::spiral(AxialCoord::new(0, 0), 20) {
            if generate_tile(&a, coord) != generate_tile(&b, coord) {
                differences += 1;
            }
        }
        assert!(differences > 20, "seeds produced almost identical worlds");
    }

    #[test]
    fn direct_tiles_match_chunk_generation_across_boundaries() {
        let config = config(11);
        for chunk in [
            ChunkCoord::new(0, 0),
            ChunkCoord::new(-1, 0),
            ChunkCoord::new(0, -1),
            ChunkCoord::new(-1, -1),
        ] {
            for (coord, generated) in generate_chunk(&config, chunk) {
                assert_eq!(generate_tile(&config, coord), Some(generated));
            }
        }
    }

    #[test]
    fn out_of_bounds_tiles_are_rejected() {
        let config = config(3);
        assert!(generate_tile(&config, hex::from_offset(-1, 0)).is_none());
        assert!(generate_tile(&config, hex::from_offset(0, -1)).is_none());
        assert!(generate_tile(&config, hex::from_offset(config.width, 0)).is_none());
        assert!(generate_tile(&config, hex::from_offset(0, config.height)).is_none());
        assert!(generate_tile(&config, hex::from_offset(0, 0)).is_some());
    }

    #[test]
    fn chunk_generation_stays_within_world_bounds() {
        let config = config(5);
        for chunk in [
            ChunkCoord::new(0, 0),
            ChunkCoord::new(1, 1),
            ChunkCoord::new(-1, -1),
            ChunkCoord::new(8, 8),
        ] {
            for (coord, _) in generate_chunk(&config, chunk) {
                assert!(contains(&config, coord), "{coord:?} escaped bounds");
                assert_eq!(hex::chunk_of(coord, config.chunk_size), chunk);
            }
        }
    }

    #[test]
    fn world_contains_multiple_terrain_types() {
        let config = config(42);
        let mut seen = std::collections::BTreeSet::new();
        for chunk_x in 0..4 {
            for chunk_y in 0..4 {
                for (_, tile) in generate_chunk(&config, ChunkCoord::new(chunk_x, chunk_y)) {
                    seen.insert(tile.terrain);
                }
            }
        }
        assert!(seen.len() >= 5, "only generated {seen:?}");
        assert!(seen.contains(&TerrainType::Plains) || seen.contains(&TerrainType::Forest));
    }

    #[test]
    fn richness_is_bounded() {
        let config = config(9);
        for coord in hex::spiral(AxialCoord::new(10, 10), 20) {
            if let Some(tile) = generate_tile(&config, coord) {
                if tile.resource.is_some() {
                    assert!((1..=5).contains(&tile.richness));
                } else {
                    assert_eq!(tile.richness, 0);
                }
            }
        }
    }
}
