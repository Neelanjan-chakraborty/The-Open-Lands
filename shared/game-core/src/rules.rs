//! Pure territory and warfare rules shared by validation code and tests.

use thiserror::Error;
use tol_model::{KingdomId, PlayerId, TerrainType};

/// Maximum number of tiles from a supplied territory that a player may claim.
pub const DEFAULT_MAX_SUPPLY_DISTANCE: i32 = 3;

/// Base gold cost to claim one tile.
pub const BASE_CLAIM_COST: i64 = 50;

/// Additional gold per tile of distance from the nearest supplied territory.
pub const CLAIM_COST_PER_DISTANCE: i64 = 25;

#[must_use]
pub fn claim_cost(distance_from_supply: i32) -> i64 {
    BASE_CLAIM_COST + i64::from(distance_from_supply.max(0)) * CLAIM_COST_PER_DISTANCE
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
mod tests {
    use super::*;
    use uuid::Uuid;

    fn check() -> ClaimCheck {
        ClaimCheck {
            terrain: TerrainType::Plains,
            owner: None,
            owner_kingdom: None,
            player: PlayerId::from_uuid(Uuid::nil()),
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
        assert_eq!(
            claim_cost(3),
            BASE_CLAIM_COST + 3 * CLAIM_COST_PER_DISTANCE
        );
    }
}
