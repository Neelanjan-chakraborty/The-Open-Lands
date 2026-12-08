//! Pure territory and warfare rules shared by validation code and tests.

use thiserror::Error;
use tol_model::{AxialCoord, KingdomId, PlayerId, TerrainType};

/// Maximum number of tiles from a supplied territory that a player may claim.
pub const DEFAULT_MAX_SUPPLY_DISTANCE: i32 = 5;

/// Maximum claim distance for a settlement with the given supply bonus.
#[must_use]
pub fn max_supply_distance(supply_bonus: i32) -> i32 {
    DEFAULT_MAX_SUPPLY_DISTANCE + supply_bonus.max(0)
}

/// Territory granted around a new settlement, measured in hex rings.
pub const STARTING_TERRITORY_RADIUS: i32 = 3;

/// A settlement is founded only where every tile within this many rings is claimable land (the rest of the
/// starting territory may include the odd bit of water, which is simply not granted).
pub const SPAWN_CLEAR_RADIUS: i32 = 1;

/// Minimum distance between two settlements in the same world.
pub const MIN_SETTLEMENT_SPACING: i32 = 8;

/// Base gold cost to claim one tile.
pub const BASE_CLAIM_COST: i64 = 50;

/// Additional gold per tile of distance from the nearest supplied territory.
pub const CLAIM_COST_PER_DISTANCE: i64 = 25;

#[must_use]
pub fn claim_cost(distance_from_supply: i32) -> i64 {
    BASE_CLAIM_COST + i64::from(distance_from_supply.max(0)) * CLAIM_COST_PER_DISTANCE
}

/// The pact the town-hall card offers: what each side puts in escrow (returned in full at a clean end) and how
/// long it lasts.
pub const ALLY_DEFAULT_WOOD: i64 = 20;
pub const ALLY_DEFAULT_GOLD: i64 = 20;
pub const ALLY_DEFAULT_TERM_HOURS: i64 = 72;

/// Buying a hive (a tile and its six neighbours) in one go costs this much less than buying them one by one.
pub const HIVE_DISCOUNT_PERCENT: i64 = 30;

/// A hive that would claim fewer tiles than this is refused (the rest are water, owned or out of reach).
pub const HIVE_MIN_TILES: usize = 3;

/// The seven tiles of the hive around `center`: the centre first, then its neighbours.
#[must_use]
pub fn hive_tiles(center: AxialCoord) -> [AxialCoord; 7] {
    let n = crate::hex::neighbors(center);
    [center, n[0], n[1], n[2], n[3], n[4], n[5]]
}

/// What one tile of a hive costs, given what it would cost on its own.
#[must_use]
pub fn hive_cost(single_cost: i64) -> i64 {
    single_cost * (100 - HIVE_DISCOUNT_PERCENT) / 100
}

/// Where a refugee camp is pitched after a capital falls: empty ground first,
/// then as far from the danger as possible, then by coordinate for determinism.
#[must_use]
pub fn choose_camp_tile(
    candidates: &[(AxialCoord, bool)],
    danger: AxialCoord,
) -> Option<AxialCoord> {
    candidates
        .iter()
        .min_by_key(|(coord, has_building)| {
            (
                *has_building,
                -crate::hex::distance(*coord, danger),
                coord.q,
                coord.r,
            )
        })
        .map(|(coord, _)| *coord)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaimCheck {
    pub terrain: TerrainType,
    pub owner: Option<PlayerId>,
    pub owner_kingdom: Option<KingdomId>,
    pub player: PlayerId,
    pub player_kingdom: Option<KingdomId>,
    pub protected: bool,
    pub adjacent_to_supply: bool,
    pub distance_from_supply: i32,
    pub gold_available: i64,
    pub gold_cost: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettlementCheck {
    pub in_bounds: bool,
    pub terrain: TerrainType,
    pub occupied: bool,
    pub nearest_settlement_distance: Option<i32>,
}

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum SettlementRejection {
    #[error("settlement is outside the world")]
    OutOfBounds,
    #[error("settlements cannot be founded on water")]
    Water,
    #[error("that tile is already occupied")]
    Occupied,
    #[error("too close to another settlement")]
    TooClose,
}

/// Validate a settlement location without mutating anything.
pub fn validate_settlement(check: &SettlementCheck) -> Result<(), SettlementRejection> {
    if !check.in_bounds {
        return Err(SettlementRejection::OutOfBounds);
    }
    if !check.terrain.is_claimable() {
        return Err(SettlementRejection::Water);
    }
    if check.occupied {
        return Err(SettlementRejection::Occupied);
    }
    if let Some(distance) = check.nearest_settlement_distance
        && distance < MIN_SETTLEMENT_SPACING
    {
        return Err(SettlementRejection::TooClose);
    }
    Ok(())
}

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum ClaimRejection {
    #[error("tile is outside the world")]
    OutOfBounds,
    #[error("water tiles cannot be claimed")]
    Water,
    #[error("a protected territory cannot be claimed")]
    Protected,
    #[error("tile is already owned")]
    AlreadyOwned,
    #[error("tile is not reachable from your supply network")]
    NoSupplyConnection,
    #[error("tile is too far from your supply network")]
    TooFarFromSupply,
    #[error("not enough gold")]
    InsufficientGold,
}

/// Validate a claim without mutating anything. Callers must still perform the
/// authoritative update inside one database transaction with row locks.
pub fn validate_claim(check: &ClaimCheck) -> Result<(), ClaimRejection> {
    if !check.terrain.is_claimable() {
        return Err(ClaimRejection::Water);
    }
    if check.protected {
        return Err(ClaimRejection::Protected);
    }
    match check.owner {
        Some(owner) if owner == check.player => return Err(ClaimRejection::AlreadyOwned),
        Some(_) => return Err(ClaimRejection::AlreadyOwned),
        None => {}
    }
    if check.owner_kingdom.is_some() && check.owner_kingdom != check.player_kingdom {
        return Err(ClaimRejection::AlreadyOwned);
    }
    if !check.adjacent_to_supply {
        return Err(ClaimRejection::NoSupplyConnection);
    }
    if check.distance_from_supply > DEFAULT_MAX_SUPPLY_DISTANCE {
        return Err(ClaimRejection::TooFarFromSupply);
    }
    if check.gold_available < check.gold_cost.max(0) {
        return Err(ClaimRejection::InsufficientGold);
    }
    Ok(())
}

#[cfg(test)]
mod camp_tests {
    use super::*;

    #[test]
    fn camps_prefer_empty_ground_then_distance() {
        let danger = AxialCoord::new(0, 0);
        let near_empty = AxialCoord::new(1, 0);
        let far_empty = AxialCoord::new(3, 0);
        let far_built = AxialCoord::new(5, 0);
        let picked = choose_camp_tile(
            &[(far_built, true), (near_empty, false), (far_empty, false)],
            danger,
        );
        assert_eq!(picked, Some(far_empty));
        assert_eq!(
            choose_camp_tile(&[(far_built, true), (AxialCoord::new(2, 0), true)], danger),
            Some(far_built)
        );
        assert_eq!(choose_camp_tile(&[], danger), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check() -> ClaimCheck {
        ClaimCheck {
            terrain: TerrainType::Plains,
            owner: None,
            owner_kingdom: None,
            player: PlayerId::new(),
            player_kingdom: None,
            protected: false,
            adjacent_to_supply: true,
            distance_from_supply: 1,
            gold_available: 1_000,
            gold_cost: claim_cost(1),
        }
    }

    #[test]
    fn valid_claim_passes() {
        assert_eq!(validate_claim(&check()), Ok(()));
    }

    #[test]
    fn water_is_rejected() {
        let mut check = check();
        check.terrain = TerrainType::Lake;
        assert_eq!(validate_claim(&check), Err(ClaimRejection::Water));
    }

    #[test]
    fn protected_tiles_are_rejected() {
        let mut check = check();
        check.protected = true;
        assert_eq!(validate_claim(&check), Err(ClaimRejection::Protected));
    }

    #[test]
    fn supply_distance_is_limited() {
        let mut check = check();
        check.distance_from_supply = DEFAULT_MAX_SUPPLY_DISTANCE + 1;
        assert_eq!(
            validate_claim(&check),
            Err(ClaimRejection::TooFarFromSupply)
        );
    }

    #[test]
    fn claim_cost_scales_with_distance() {
        assert_eq!(claim_cost(0), BASE_CLAIM_COST);
        assert_eq!(claim_cost(3), BASE_CLAIM_COST + 3 * CLAIM_COST_PER_DISTANCE);
    }

    #[test]
    fn valid_settlement_passes() {
        let check = SettlementCheck {
            in_bounds: true,
            terrain: TerrainType::Plains,
            occupied: false,
            nearest_settlement_distance: Some(MIN_SETTLEMENT_SPACING),
        };
        assert_eq!(validate_settlement(&check), Ok(()));
    }

    #[test]
    fn settlement_rejects_water_and_crowding() {
        let mut check = SettlementCheck {
            in_bounds: true,
            terrain: TerrainType::Lake,
            occupied: false,
            nearest_settlement_distance: None,
        };
        assert_eq!(validate_settlement(&check), Err(SettlementRejection::Water));

        check.terrain = TerrainType::Plains;
        check.nearest_settlement_distance = Some(MIN_SETTLEMENT_SPACING - 1);
        assert_eq!(
            validate_settlement(&check),
            Err(SettlementRejection::TooClose)
        );
    }

    #[test]
    fn a_hive_is_a_tile_and_its_six_neighbours_and_is_cheaper_than_buying_singly() {
        let centre = AxialCoord::new(10, 10);
        let tiles = hive_tiles(centre);
        assert_eq!(tiles[0], centre);
        assert_eq!(
            tiles
                .iter()
                .filter(|t| crate::hex::distance(**t, centre) == 1)
                .count(),
            6
        );
        assert_eq!(hive_cost(100), 70);
        assert!(hive_cost(claim_cost(2)) < claim_cost(2));
        assert_eq!(hive_cost(0), 0);
    }
}
