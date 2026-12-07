//! Axial hex-grid mathematics.
//!
//! Coordinates are stored as axial `(q, r)` pairs. Cube coordinates use the
//! implicit third axis `s = -q - r`. Chunking uses Euclidean division so
//! negative coordinates map to the expected negative chunk indices.

use tol_model::{AxialCoord, ChunkCoord};

/// Neighbour deltas in clockwise order.
pub const NEIGHBOR_DELTAS: [(i32, i32); 6] = [(1, 0), (1, -1), (0, -1), (-1, 0), (-1, 1), (0, 1)];

#[must_use]
pub fn neighbor(coord: AxialCoord, direction: usize) -> AxialCoord {
    let (dq, dr) = NEIGHBOR_DELTAS[direction % NEIGHBOR_DELTAS.len()];
    AxialCoord::new(coord.q + dq, coord.r + dr)
}

#[must_use]
pub fn neighbors(coord: AxialCoord) -> [AxialCoord; 6] {
    let mut result = [coord; 6];
    for (index, slot) in result.iter_mut().enumerate() {
        *slot = neighbor(coord, index);
    }
    result
}

#[must_use]
pub fn distance(a: AxialCoord, b: AxialCoord) -> i32 {
    let dq = a.q - b.q;
    let dr = a.r - b.r;
    let ds = a.s() - b.s();
    (dq.abs() + dr.abs() + ds.abs()) / 2
}

/// All coordinates exactly `radius` steps away from `center`.
#[must_use]
pub fn ring(center: AxialCoord, radius: i32) -> Vec<AxialCoord> {
    if radius <= 0 {
        return vec![center];
    }

    let mut results = Vec::with_capacity((6 * radius) as usize);
    let mut cursor = AxialCoord::new(
        center.q + NEIGHBOR_DELTAS[4].0 * radius,
        center.r + NEIGHBOR_DELTAS[4].1 * radius,
    );

    for direction in 0..6 {
        for _ in 0..radius {
            results.push(cursor);
            cursor = neighbor(cursor, direction);
        }
    }

    results
}

/// All coordinates within `radius` of `center`, including the center.
#[must_use]
pub fn spiral(center: AxialCoord, radius: i32) -> Vec<AxialCoord> {
    let radius = radius.max(0);
    let mut results = Vec::with_capacity((1 + 3 * radius * (radius + 1)) as usize);
    results.push(center);
    for ring_radius in 1..=radius {
        results.extend(ring(center, ring_radius));
    }
    results
}

/// Convert axial coordinates to odd-r offset coordinates.
#[must_use]
pub fn to_offset(coord: AxialCoord) -> (i32, i32) {
    let col = coord.q + (coord.r - (coord.r & 1)) / 2;
    (col, coord.r)
}

/// Convert odd-r offset coordinates to axial coordinates.
#[must_use]
pub fn from_offset(col: i32, row: i32) -> AxialCoord {
    let q = col - (row - (row & 1)) / 2;
    AxialCoord::new(q, row)
}

#[must_use]
pub fn chunk_of(coord: AxialCoord, chunk_size: i32) -> ChunkCoord {
    let size = chunk_size.max(1);
    ChunkCoord::new(coord.q.div_euclid(size), coord.r.div_euclid(size))
}

#[must_use]
pub fn chunk_origin(chunk: ChunkCoord, chunk_size: i32) -> AxialCoord {
    let size = chunk_size.max(1);
    AxialCoord::new(chunk.x * size, chunk.y * size)
}

#[must_use]
pub fn chunk_tiles(chunk: ChunkCoord, chunk_size: i32) -> Vec<AxialCoord> {
    let size = chunk_size.max(1);
    let origin = chunk_origin(chunk, size);
    let mut tiles = Vec::with_capacity((size * size) as usize);
    for dq in 0..size {
        for dr in 0..size {
            tiles.push(AxialCoord::new(origin.q + dq, origin.r + dr));
        }
    }
    tiles
}

/// Pointy-top axial coordinate to world-space centre.
#[must_use]
pub fn hex_to_pixel(coord: AxialCoord, size: f32) -> (f32, f32) {
    let q = coord.q as f32;
    let r = coord.r as f32;
    let x = size * (3.0_f32.sqrt() * q + (3.0_f32.sqrt() / 2.0) * r);
    let y = size * 1.5 * r;
    (x, y)
}

/// Inverse of [`hex_to_pixel`]: the tile whose hexagon contains a world-space point (cube rounding).
#[must_use]
pub fn pixel_to_hex(x: f32, y: f32, size: f32) -> AxialCoord {
    let r = y / (size * 1.5);
    let q = x / (size * 3.0_f32.sqrt()) - r / 2.0;
    let (cx, cz) = (q, r);
    let cy = -cx - cz;
    let (mut rx, mut ry, mut rz) = (cx.round(), cy.round(), cz.round());
    let (dx, dy, dz) = ((rx - cx).abs(), (ry - cy).abs(), (rz - cz).abs());
    if dx > dy && dx > dz {
        rx = -ry - rz;
    } else if dy > dz {
        ry = -rx - rz;
    } else {
        rz = -rx - ry;
    }
    let _ = ry;
    AxialCoord::new(rx as i32, rz as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_to_hex_inverts_hex_to_pixel_and_covers_the_whole_hexagon() {
        for q in -40..40 {
            for r in -40..40 {
                let c = AxialCoord::new(q, r);
                let (x, y) = hex_to_pixel(c, 28.0);
                assert_eq!(pixel_to_hex(x, y, 28.0), c, "centre of {c:?}");
                // points well inside the hexagon (radius 20 of 28) map back to the same tile
                for k in 0..6 {
                    let a = std::f32::consts::FRAC_PI_3 * k as f32 + 0.3;
                    assert_eq!(
                        pixel_to_hex(x + 20.0 * a.cos(), y + 20.0 * a.sin(), 28.0),
                        c
                    );
                }
            }
        }
    }

    #[test]
    fn offset_roundtrip_handles_negative_rows() {
        for col in -50..=50 {
            for row in -50..=50 {
                let axial = from_offset(col, row);
                assert_eq!(to_offset(axial), (col, row), "at ({col}, {row})");
            }
        }
    }

    #[test]
    fn distance_is_symmetric_and_zero_at_origin() {
        let origin = AxialCoord::new(0, 0);
        assert_eq!(distance(origin, origin), 0);
        for coord in spiral(origin, 4) {
            assert_eq!(distance(origin, coord), distance(coord, origin));
        }
    }

    #[test]
    fn neighbours_are_one_step_away() {
        let origin = AxialCoord::new(3, -2);
        for neighbour in neighbors(origin) {
            assert_eq!(distance(origin, neighbour), 1);
        }
    }

    #[test]
    fn ring_has_six_times_radius_tiles() {
        for radius in 1..=6 {
            assert_eq!(
                ring(AxialCoord::new(0, 0), radius).len(),
                (6 * radius) as usize
            );
        }
    }

    #[test]
    fn spiral_size_matches_hex_formula() {
        for radius in 0..=5 {
            assert_eq!(
                spiral(AxialCoord::new(2, -1), radius).len(),
                (1 + 3 * radius * (radius + 1)) as usize
            );
        }
    }

    #[test]
    fn chunking_handles_negative_coordinates() {
        assert_eq!(chunk_of(AxialCoord::new(0, 0), 16), ChunkCoord::new(0, 0));
        assert_eq!(chunk_of(AxialCoord::new(15, 15), 16), ChunkCoord::new(0, 0));
        assert_eq!(chunk_of(AxialCoord::new(16, 16), 16), ChunkCoord::new(1, 1));
        assert_eq!(
            chunk_of(AxialCoord::new(-1, -1), 16),
            ChunkCoord::new(-1, -1)
        );
        assert_eq!(
            chunk_of(AxialCoord::new(-16, -16), 16),
            ChunkCoord::new(-1, -1)
        );
        assert_eq!(
            chunk_of(AxialCoord::new(-17, -17), 16),
            ChunkCoord::new(-2, -2)
        );
    }

    #[test]
    fn chunk_tiles_stay_inside_chunk() {
        let chunk = ChunkCoord::new(-2, 3);
        let tiles = chunk_tiles(chunk, 8);
        assert_eq!(tiles.len(), 64);
        for tile in tiles {
            assert_eq!(chunk_of(tile, 8), chunk);
        }
    }
}
