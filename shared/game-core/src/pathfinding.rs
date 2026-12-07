//! Bounded A* over the deterministic world. Terrain is generated on demand, so
//! no tile data needs to be loaded and no search can touch the whole world.

use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap},
};

use tol_config::WorldConfig;
use tol_model::AxialCoord;

use crate::{combat::movement_cost_percent, hex, worldgen};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path {
    /// Tiles entered, excluding the start and including the destination.
    pub tiles: Vec<AxialCoord>,
    pub seconds: i64,
}

fn step_seconds(seconds_per_tile: i64, cost_percent: i64, speed_percent: i64) -> i64 {
    (seconds_per_tile * cost_percent / speed_percent.max(1)).max(1)
}

fn tile_cost(config: &WorldConfig, coord: AxialCoord) -> Option<i64> {
    let tile = worldgen::generate_tile(config, coord)?;
    movement_cost_percent(tile.terrain)
}

/// Cheapest route from `from` to `to` that never leaves `max_distance` hexes of
/// `from`. Returns `None` when the destination is unreachable or impassable.
#[must_use]
pub fn find_path(
    config: &WorldConfig,
    from: AxialCoord,
    to: AxialCoord,
    max_distance: i32,
    seconds_per_tile: i64,
    speed_percent: i64,
) -> Option<Path> {
    if from == to || hex::distance(from, to) > max_distance {
        return None;
    }
    tile_cost(config, to)?;

    let min_step = step_seconds(seconds_per_tile, 100, speed_percent);
    let mut best: HashMap<AxialCoord, i64> = HashMap::from([(from, 0)]);
    let mut parent: HashMap<AxialCoord, AxialCoord> = HashMap::new();
    let mut open = BinaryHeap::new();
    open.push(Reverse((
        i64::from(hex::distance(from, to)) * min_step,
        0_i64,
        from.q,
        from.r,
    )));

    while let Some(Reverse((_, cost, q, r))) = open.pop() {
        let current = AxialCoord::new(q, r);
        if best.get(&current).is_some_and(|known| *known < cost) {
            continue;
        }
        if current == to {
            let mut tiles = vec![to];
            let mut cursor = to;
            while let Some(previous) = parent.get(&cursor) {
                if *previous == from {
                    break;
                }
                tiles.push(*previous);
                cursor = *previous;
            }
            tiles.reverse();
            return Some(Path {
                tiles,
                seconds: cost,
            });
        }

        for next in hex::neighbors(current) {
            if hex::distance(from, next) > max_distance {
                continue;
            }
            let Some(percent) = tile_cost(config, next) else {
                continue;
            };
            let next_cost = cost + step_seconds(seconds_per_tile, percent, speed_percent);
            if best.get(&next).is_none_or(|known| next_cost < *known) {
                best.insert(next, next_cost);
                parent.insert(next, current);
                let estimate = next_cost + i64::from(hex::distance(next, to)) * min_step;
                open.push(Reverse((estimate, next_cost, next.q, next.r)));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world() -> WorldConfig {
        WorldConfig::default()
    }

    fn land_near_origin() -> AxialCoord {
        hex::spiral(AxialCoord::new(0, 0), 20)
            .into_iter()
            .find(|coord| tile_cost(&world(), *coord).is_some())
            .expect("land near the origin")
    }

    #[test]
    fn adjacent_land_is_one_step() {
        // some land tile with a plain (cost 100) neighbour
        let (start, next) = hex::spiral(AxialCoord::new(40, 40), 30)
            .into_iter()
            .filter(|c| tile_cost(&world(), *c).is_some())
            .find_map(|c| {
                hex::neighbors(c)
                    .into_iter()
                    .find(|n| tile_cost(&world(), *n) == Some(100))
                    .map(|n| (c, n))
            })
            .expect("land beside a plain tile");
        let path = find_path(&world(), start, next, 12, 600, 100).unwrap();
        assert_eq!(path.tiles, vec![next]);
        assert_eq!(path.seconds, 600);
    }

    #[test]
    fn paths_are_deterministic_connected_and_bounded() {
        let start = land_near_origin();
        for target in hex::ring(start, 4) {
            let first = find_path(&world(), start, target, 12, 600, 100);
            assert_eq!(first, find_path(&world(), start, target, 12, 600, 100));
            if let Some(path) = first {
                let mut previous = start;
                for tile in &path.tiles {
                    assert_eq!(hex::distance(previous, *tile), 1);
                    assert!(tile_cost(&world(), *tile).is_some());
                    previous = *tile;
                }
                assert_eq!(previous, target);
                assert!(path.seconds >= 4 * 600);
            }
        }
    }

    #[test]
    fn faster_units_arrive_sooner_and_range_is_enforced() {
        let start = land_near_origin();
        let target = hex::ring(start, 3)
            .into_iter()
            .find(|coord| find_path(&world(), start, *coord, 12, 600, 100).is_some())
            .expect("reachable tile");
        let slow = find_path(&world(), start, target, 12, 600, 100).unwrap();
        let fast = find_path(&world(), start, target, 12, 600, 200).unwrap();
        assert!(fast.seconds * 2 <= slow.seconds + 3);
        assert!(find_path(&world(), start, target, 2, 600, 100).is_none());
        assert!(find_path(&world(), start, start, 12, 600, 100).is_none());
    }

    #[test]
    fn water_destinations_are_rejected() {
        let start = land_near_origin();
        let lake = hex::spiral(start, 12).into_iter().find(|coord| {
            tile_cost(&world(), *coord).is_none() && worldgen::contains(&world(), *coord)
        });
        if let Some(lake) = lake {
            assert!(find_path(&world(), start, lake, 12, 600, 100).is_none());
        }
    }
}
