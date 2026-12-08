use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tol_model::{PlayerId, ResourceKind, Settlement, SettlementId, WorldId};

use crate::{FieldError, world::TileDto};

pub const MIN_SETTLEMENT_NAME_LEN: usize = 2;
pub const MAX_SETTLEMENT_NAME_LEN: usize = 32;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FoundSettlementRequest {
    /// Optional capital name. The server derives one from the player's
    /// civilization when absent.
    pub name: Option<String>,
    /// Optional founding tile. When omitted the server selects a valid tile
    /// near the world origin.
    pub q: Option<i32>,
    pub r: Option<i32>,
}

impl FoundSettlementRequest {
    pub fn validate(&self) -> Result<(), Vec<FieldError>> {
        let mut errors = Vec::new();

        if self.q.is_some() != self.r.is_some() {
            errors.push(FieldError::new("q", "q and r must be provided together"));
        }

        if let Some(name) = &self.name {
            let name = name.trim();
            if name.len() < MIN_SETTLEMENT_NAME_LEN || name.len() > MAX_SETTLEMENT_NAME_LEN {
                errors.push(FieldError::new(
                    "name",
                    format!(
                        "settlement name must be between {MIN_SETTLEMENT_NAME_LEN} and {MAX_SETTLEMENT_NAME_LEN} characters"
                    ),
                ));
            } else if !name
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || " -'".contains(character))
            {
                errors.push(FieldError::new(
                    "name",
                    "settlement name contains unsupported characters",
                ));
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    #[must_use]
    pub fn normalized_name(&self) -> Option<String> {
        self.name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(ToString::to_string)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettlementDto {
    pub settlement_id: SettlementId,
    pub world_id: WorldId,
    pub player_id: PlayerId,
    pub name: String,
    pub level: i32,
    pub q: i32,
    pub r: i32,
    pub founded_at: DateTime<Utc>,
}

impl From<Settlement> for SettlementDto {
    fn from(settlement: Settlement) -> Self {
        Self {
            settlement_id: settlement.id,
            world_id: settlement.world_id,
            player_id: settlement.player_id,
            name: settlement.name,
            level: settlement.level,
            q: settlement.coord.q,
            r: settlement.coord.r,
            founded_at: settlement.founded_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FoundSettlementResponse {
    pub settlement: SettlementDto,
    pub granted_tiles: Vec<TileDto>,
    pub protected_until: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimTileRequest {
    pub q: i32,
    pub r: i32,
}

/// Buy the tile at `(q, r)` and its six neighbours in one go, at a discount.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimHiveRequest {
    pub q: i32,
    pub r: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimHiveResponse {
    /// The tiles that were claimed (the ones that are water, owned or out of reach are left out).
    pub tiles: Vec<TileDto>,
    pub gold_spent: i64,
    pub gold_remaining: i64,
    /// What buying the same tiles one by one would have cost on top.
    pub saved: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimTileResponse {
    pub tile: TileDto,
    pub gold_spent: i64,
    pub gold_remaining: i64,
    pub distance_from_supply: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerritoryResponse {
    pub tiles: Vec<TileDto>,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceStockDto {
    pub resource: ResourceKind,
    pub amount: i64,
    pub capacity: i64,
    pub production_per_hour: i64,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceInventoryResponse {
    pub resources: Vec<ResourceStockDto>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(name: Option<&str>, q: Option<i32>, r: Option<i32>) -> FoundSettlementRequest {
        FoundSettlementRequest {
            name: name.map(ToString::to_string),
            q,
            r,
        }
    }

    #[test]
    fn valid_settlement_request_passes() {
        assert_eq!(
            request(Some("Dawn Watch"), Some(1), Some(2)).validate(),
            Ok(())
        );
        assert_eq!(request(None, None, None).validate(), Ok(()));
    }

    #[test]
    fn settlement_coordinates_must_pair() {
        assert!(request(None, Some(1), None).validate().is_err());
        assert!(request(None, None, Some(2)).validate().is_err());
    }

    #[test]
    fn settlement_name_length_is_bounded() {
        assert!(request(Some("A"), None, None).validate().is_err());
        assert!(
            request(Some(&"a".repeat(MAX_SETTLEMENT_NAME_LEN + 1)), None, None)
                .validate()
                .is_err()
        );
    }

    #[test]
    fn settlement_name_rejects_symbols() {
        assert!(
            request(Some("Dawn <Watch>"), None, None)
                .validate()
                .is_err()
        );
    }
}
