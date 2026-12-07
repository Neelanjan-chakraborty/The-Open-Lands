//! Where a building may stand: its footprint, the spacing between buildings and which terrain it can
//! clear. Pure, so the server enforces it and the client draws the same answer as a halo.
//!
//! A building is anchored on one tile; `radius` 0 takes only that tile, radius 1 takes the tile and its six
//! neighbours. Footprints are derived from the kind, so no extra state is stored.

use tol_model::{AxialCoord, BuildingKind, TerrainType};

use crate::hex;

/// Empty tiles required between two buildings' footprints.
pub const BUFFER: i32 = 1;

/// Footprint radius in tiles: 0 is a single tile, 1 is a seven-tile flower.
#[must_use]
pub const fn radius(kind: BuildingKind) -> i32 {
    match kind {
        BuildingKind::Market => 1,
        _ => 0,
    }
}

/// Every tile the building covers, anchor first.
#[must_use]
pub fn footprint(kind: BuildingKind, anchor: AxialCoord) -> Vec<AxialCoord> {
    let mut tiles = vec![anchor];
    if radius(kind) >= 1 {
        tiles.extend(hex::neighbors(anchor));
    }
    tiles
}

/// Can this building clear this terrain? Forest, mountains and swamp are obstructed (trees, rocks, bog)
/// unless the building works that land.
#[must_use]
pub fn terrain_allows(kind: BuildingKind, terrain: TerrainType) -> bool {
    match terrain {
        TerrainType::Forest => kind == BuildingKind::Lumberyard,
        TerrainType::Mountains => kind == BuildingKind::Quarry,
        TerrainType::Swamp => false,
        _ => true,
    }
}

/// Why one footprint tile is unusable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    /// Outside the map, or not the player's territory.
    NotOwned,
    Water,
    /// Forest, mountains or swamp that this building cannot clear.
    Obstructed,
    /// Another building or the capital stands here.
    Occupied,
    /// Too close to another building: the gap between them is missing.
    TooClose,
}

impl Blocked {
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::NotOwned => "not your territory",
            Self::Water => "water",
            Self::Obstructed => "trees, rock or bog in the way",
            Self::Occupied => "something stands here",
            Self::TooClose => "too close to another building",
        }
    }
}

/// What is known about one tile.
#[derive(Debug, Clone, Copy)]
pub struct TileInfo {
    pub owned: bool,
    pub terrain: TerrainType,
}

/// Judge each footprint tile of `kind` anchored at `anchor`. `tile` gives the tile (None off the map);
/// `others` are existing and queued buildings; `capital` is the settlement tile, which takes its tile but
/// needs no gap. Returns each tile with `None` when it is fine.
pub fn check(
    kind: BuildingKind,
    anchor: AxialCoord,
    tile: impl Fn(AxialCoord) -> Option<TileInfo>,
    others: &[(BuildingKind, AxialCoord)],
    capital: AxialCoord,
) -> Vec<(AxialCoord, Option<Blocked>)> {
    footprint(kind, anchor)
        .into_iter()
        .map(|c| {
            let verdict = (|| {
                let info = tile(c).filter(|t| t.owned).ok_or(Blocked::NotOwned)?;
                if !info.terrain.is_claimable() {
                    return Err(Blocked::Water);
                }
                if !terrain_allows(kind, info.terrain) {
                    return Err(Blocked::Obstructed);
                }
                if c == capital {
                    return Err(Blocked::Occupied);
                }
                for &(other, at) in others {
                    let gap = hex::distance(c, at);
                    if gap <= radius(other) {
                        return Err(Blocked::Occupied);
                    }
                    if gap <= radius(other) + BUFFER {
                        return Err(Blocked::TooClose);
                    }
                }
                Ok(())
            })();
            (c, verdict.err())
        })
        .collect()
}

/// The first problem with the whole footprint, if any.
#[must_use]
pub fn first_block(result: &[(AxialCoord, Option<Blocked>)]) -> Option<Blocked> {
    result.iter().find_map(|(_, b)| *b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(_: AxialCoord) -> Option<TileInfo> {
        Some(TileInfo {
            owned: true,
            terrain: TerrainType::Plains,
        })
    }

    #[test]
    fn farm_takes_seven_tiles_and_house_one() {
        let a = AxialCoord::new(3, 3);
        assert_eq!(footprint(BuildingKind::Market, a).len(), 7);
        assert_eq!(footprint(BuildingKind::House, a).len(), 1);
    }

    #[test]
    fn buildings_keep_a_gap() {
        let cap = AxialCoord::new(0, 0);
        let others = [(BuildingKind::House, AxialCoord::new(5, 5))];
        let at = |q, r| {
            first_block(&check(
                BuildingKind::House,
                AxialCoord::new(q, r),
                open,
                &others,
                cap,
            ))
        };
        assert_eq!(at(5, 5), Some(Blocked::Occupied));
        assert_eq!(at(6, 5), Some(Blocked::TooClose));
        assert_eq!(at(7, 5), None);
        // A market's flower reaches one tile further, so it needs more room.
        let big = first_block(&check(
            BuildingKind::Market,
            AxialCoord::new(7, 5),
            open,
            &others,
            cap,
        ));
        assert_eq!(big, Some(Blocked::TooClose));
    }

    #[test]
    fn terrain_and_ownership_block() {
        let cap = AxialCoord::new(0, 0);
        let forest = |_| {
            Some(TileInfo {
                owned: true,
                terrain: TerrainType::Forest,
            })
        };
        let run = |kind, t: &dyn Fn(AxialCoord) -> Option<TileInfo>| {
            first_block(&check(kind, AxialCoord::new(4, 4), t, &[], cap))
        };
        assert_eq!(run(BuildingKind::House, &forest), Some(Blocked::Obstructed));
        assert_eq!(run(BuildingKind::Lumberyard, &forest), None);
        let foreign = |_| {
            Some(TileInfo {
                owned: false,
                terrain: TerrainType::Plains,
            })
        };
        assert_eq!(run(BuildingKind::House, &foreign), Some(Blocked::NotOwned));
        assert_eq!(run(BuildingKind::House, &|_| None), Some(Blocked::NotOwned));
    }

    #[test]
    fn the_capital_is_occupied_but_needs_no_gap() {
        let cap = AxialCoord::new(0, 0);
        let at = |q, r| {
            first_block(&check(
                BuildingKind::House,
                AxialCoord::new(q, r),
                open,
                &[],
                cap,
            ))
        };
        assert_eq!(at(0, 0), Some(Blocked::Occupied));
        assert_eq!(at(1, 0), None);
    }
}
