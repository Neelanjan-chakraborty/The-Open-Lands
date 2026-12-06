//! Provinces: the conquerable unit of frontier land.
//!
//! The world is partitioned into hexagonal clusters of radius 3 (37 tiles)
//! whose centres sit on a lattice, so the province of any tile is a pure
//! function of its coordinates. No province data is ever loaded to answer
//! "which province is this tile in".

use tol_model::AxialCoord;

use crate::hex;

pub const PROVINCE_RADIUS: i32 = 3;
pub const PROVINCE_TILES: usize = 37;

/// Lattice basis of province centres: (4, 3) and (-3, 7); determinant 37.
const A: (i32, i32) = (4, 3);
const B: (i32, i32) = (-3, 7);

/// The centre tile of the province containing `coord`.
#[must_use]
pub fn province_of(coord: AxialCoord) -> AxialCoord {
    let (q, r) = (i64::from(coord.q), i64::from(coord.r));
    let i = (7 * q + 3 * r).div_euclid(37);
    let j = (-3 * q + 4 * r).div_euclid(37);
    let mut best: Option<(i32, AxialCoord)> = None;
    for di in 0..=1_i64 {
        for dj in 0..=1_i64 {
            let (ci, cj) = (i + di, j + dj);
            let center = AxialCoord::new(
                i32::try_from(ci * i64::from(A.0) + cj * i64::from(B.0)).unwrap_or(0),
                i32::try_from(ci * i64::from(A.1) + cj * i64::from(B.1)).unwrap_or(0),
            );
            let distance = hex::distance(coord, center);
            let better = best.is_none_or(|(d, c)| {
                distance < d || (distance == d && (center.q, center.r) < (c.q, c.r))
            });
            if better {
                best = Some((distance, center));
            }
        }
    }
    best.map_or(coord, |(_, center)| center)
}

/// Every tile of the province centred on `center`, in spiral order.
#[must_use]
pub fn province_tiles(center: AxialCoord) -> Vec<AxialCoord> {
    hex::spiral(center, PROVINCE_RADIUS)
}

#[must_use]
pub fn same_province(a: AxialCoord, b: AxialCoord) -> bool {
    province_of(a) == province_of(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tile_belongs_to_exactly_the_province_that_lists_it() {
        for q in -60..60 {
            for r in -60..60 {
                let tile = AxialCoord::new(q, r);
                let center = province_of(tile);
                assert!(
                    hex::distance(tile, center) <= PROVINCE_RADIUS,
                    "{tile:?} is too far from its centre {center:?}"
                );
                assert!(province_tiles(center).contains(&tile));
                assert_eq!(province_of(center), center, "a centre belongs to itself");
            }
        }
    }

    #[test]
    fn provinces_have_thirty_seven_tiles_and_do_not_overlap() {
        let center = province_of(AxialCoord::new(10, 10));
        let tiles = province_tiles(center);
        assert_eq!(tiles.len(), PROVINCE_TILES);
        assert!(tiles.iter().all(|tile| province_of(*tile) == center));

        let neighbour = province_of(AxialCoord::new(center.q + 4, center.r + 3));
        assert_ne!(neighbour, center);
        for tile in province_tiles(neighbour) {
            assert!(!tiles.contains(&tile));
        }
    }

    #[test]
    fn the_mapping_is_stable_across_the_origin() {
        assert_eq!(province_of(AxialCoord::new(0, 0)), AxialCoord::new(0, 0));
        let negative = province_of(AxialCoord::new(-5, -2));
        assert!(hex::distance(AxialCoord::new(-5, -2), negative) <= PROVINCE_RADIUS);
    }
}
