use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tol_model::{Building, BuildingId, BuildingKind, PlayerId, QueueItem, QueueItemId, QueueKind};

use crate::territory::ResourceStockDto;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildingDto {
    pub id: BuildingId,
    pub kind: BuildingKind,
    pub level: i32,
    pub q: i32,
    pub r: i32,
    pub created_at: DateTime<Utc>,
    /// Who originally built it and in which culture; kept across conquest.
    pub builder_player_id: Option<PlayerId>,
    pub culture: Option<String>,
    /// Produces less until repaired (set when a province changes hands).
    pub damaged: bool,
    /// Left damaged too long: produces nothing until repaired.
    #[serde(default)]
    pub ruined: bool,
    pub captured_from: Option<PlayerId>,
    pub captured_at: Option<DateTime<Utc>>,
}

impl From<Building> for BuildingDto {
    fn from(building: Building) -> Self {
        Self {
            id: building.id,
            kind: building.kind,
            level: building.level,
            q: building.q,
            r: building.r,
            created_at: building.created_at,
            builder_player_id: building.builder_player_id,
            culture: building.culture,
            damaged: building.damaged,
            ruined: building.ruined,
            captured_from: building.captured_from,
            captured_at: building.captured_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueItemDto {
    pub id: QueueItemId,
    pub kind: QueueKind,
    pub building_kind: Option<BuildingKind>,
    pub building_id: Option<BuildingId>,
    pub q: Option<i32>,
    pub r: Option<i32>,
    pub target_level: i32,
    pub started_at: DateTime<Utc>,
    pub completes_at: DateTime<Utc>,
}

impl From<QueueItem> for QueueItemDto {
    fn from(item: QueueItem) -> Self {
        Self {
            id: item.id,
            kind: item.kind,
            building_kind: item.building_kind,
            building_id: item.building_id,
            q: item.coord.map(|coord| coord.q),
            r: item.coord.map(|coord| coord.r),
            target_level: item.target_level,
            started_at: item.started_at,
            completes_at: item.completes_at,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ResourceAmountsDto {
    pub food: i64,
    pub wood: i64,
    pub stone: i64,
    pub gold: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PopulationDto {
    /// Housing: the most people the settlement can hold.
    pub capacity: i64,
    /// Workers employed by buildings.
    pub used: i64,
    /// People who could take a new job (`current - used`).
    pub free: i64,
    /// People living there now; grows toward `capacity` while food is positive.
    #[serde(default)]
    pub current: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EconomySnapshotResponse {
    pub server_time: DateTime<Utc>,
    pub settlement_level: i32,
    pub max_settlement_level: i32,
    pub resources: Vec<ResourceStockDto>,
    pub population: PopulationDto,
    pub happiness: u8,
    pub production_multiplier_percent: i64,
    pub supply_bonus: i32,
    pub buildings: Vec<BuildingDto>,
    pub queue: Vec<QueueItemDto>,
    /// While set, the player enjoys refugee bonuses after losing a capital.
    pub refuge_until: Option<DateTime<Utc>>,
    /// Cart relocations still available (0 or 1).
    pub refuge_relocations: i32,
    /// Refunds waiting for storage room; collect them with `POST /economy/claims/collect`.
    pub held: ResourceAmountsDto,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelocateRequest {
    pub q: i32,
    pub r: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectResponse {
    pub gained: ResourceAmountsDto,
    pub economy: EconomySnapshotResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildRequest {
    pub kind: BuildingKind,
    pub q: i32,
    pub r: i32,
}

/// Put a finished building down on another tile of your land.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoveBuildingRequest {
    pub q: i32,
    pub r: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConstructionResponse {
    pub item: QueueItemDto,
    pub economy: EconomySnapshotResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CancelConstructionResponse {
    pub item_id: QueueItemId,
    pub refunded: ResourceAmountsDto,
    pub economy: EconomySnapshotResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DemolishResponse {
    pub building_id: BuildingId,
    pub refunded: ResourceAmountsDto,
    pub economy: EconomySnapshotResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildingsResponse {
    pub buildings: Vec<BuildingDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConstructionQueueResponse {
    pub queue: Vec<QueueItemDto>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_request_uses_snake_case_kind() {
        let request: BuildRequest =
            serde_json::from_str(r#"{"kind":"lumberyard","q":1,"r":-2}"#).unwrap();
        assert_eq!(request.kind, BuildingKind::Lumberyard);
        assert!(serde_json::from_str::<BuildRequest>(r#"{"kind":"castle","q":0,"r":0}"#).is_err());
    }
}
