//! Wire types for vision, joint defence, vassal tribute, policies, combat
//! history, and the transport-neutral real-time battle messages.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tol_core::realtime::{Action, Side, Snapshot};
use tol_model::{AxialCoord, Troops, UnitKind};
use uuid::Uuid;

use crate::{economy::ResourceAmountsDto, military::CoordDto};

// ------------------------------------------------- real-time battle messages

/// Everything the server may send over a live-battle channel. The transport
/// (WebSocket today) only carries these; game logic never sees the wire.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LiveServerMessage {
    Waiting,
    Battle {
        battle_id: Uuid,
        side: Side,
        snapshot: Option<Snapshot>,
    },
    Snapshot {
        battle_id: Option<Uuid>,
        snapshot: Snapshot,
    },
    Finished {
        battle_id: Option<Uuid>,
    },
    Error {
        message: String,
    },
}

/// The only thing a client may send: an order for one of its squads.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LiveClientMessage {
    pub squad: UnitKind,
    pub action: Action,
}

// -------------------------------------------------------- live-state mirror

/// Returned by `POST /mirror/link`: everything a client needs to connect to
/// the SpacetimeDB mirror and prove which player it is. The signature is only
/// valid for `player_id` until `expires_unix`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MirrorLinkResponse {
    pub url: String,
    pub database: String,
    pub player_id: Uuid,
    pub expires_unix: i64,
    pub mac: String,
}

// ------------------------------------------------------------------ vision

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VisionLevelDto {
    Map,
    Full,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SetVisionRequest {
    /// `null` stops sharing.
    pub level: Option<VisionLevelDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisibleTileDto {
    pub q: i32,
    pub r: i32,
    pub owner_player_id: Option<Uuid>,
    pub tile_class: String,
    pub via: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisibleArmyDto {
    pub id: Uuid,
    pub player_id: Uuid,
    pub q: i32,
    pub r: i32,
    pub status: String,
    pub troops: Troops,
    pub via: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntelDto {
    pub province: CoordDto,
    pub scouted_at: DateTime<Utc>,
    pub snapshot: serde_json::Value,
    pub shared_by: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisibleBuildingDto {
    pub q: i32,
    pub r: i32,
    pub owner_player_id: Uuid,
    pub kind: i16,
    pub level: i32,
    /// A building still going up: when the work started and ends (unix milliseconds).
    #[serde(default)]
    pub site: Option<(i64, i64)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisibleSettlementDto {
    pub q: i32,
    pub r: i32,
    pub owner_player_id: Uuid,
    pub name: String,
    pub level: i32,
}

/// Who an owner in a vision answer is (for name tags and the player card).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerTagDto {
    pub player_id: Uuid,
    pub name: String,
    pub title: String,
    pub avatar: i16,
    /// Their settlement level.
    pub level: i32,
    pub kingdom: Option<String>,
    /// `ally`, `war` or `none`, as seen by the viewer.
    pub relation: String,
    /// Connected to the world right now.
    #[serde(default)]
    pub online: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisionResponse {
    /// The owners of everything listed below.
    #[serde(default)]
    pub players: Vec<PlayerTagDto>,
    /// Other players' buildings inside my own sight, and all of those of allies who share at the `full` level.
    #[serde(default)]
    pub buildings: Vec<VisibleBuildingDto>,
    #[serde(default)]
    pub settlements: Vec<VisibleSettlementDto>,
    pub tiles: Vec<VisibleTileDto>,
    pub armies: Vec<VisibleArmyDto>,
    pub intel: Vec<IntelDto>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DefenceGrantRequest {
    pub enabled: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DefenceRequestBody {
    pub q: i32,
    pub r: i32,
}

// ------------------------------------------------------------------ tribute

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AdjustTributeRequest {
    /// Lower the rate (raising needs a new treaty).
    pub percent: Option<i32>,
    pub suspended: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TributeEntryDto {
    pub id: i64,
    pub vassal_kingdom_id: Uuid,
    pub overlord_kingdom_id: Uuid,
    pub from_player_id: Option<Uuid>,
    pub resource: String,
    pub basis: i64,
    pub percent: i32,
    pub amount: i64,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub delivered_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TributeResponse {
    pub entries: Vec<TributeEntryDto>,
}

// ----------------------------------------------------------------- policies

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SetPolicyRequest {
    pub key: String,
    pub value: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyDto {
    pub key: String,
    pub active: serde_json::Value,
    pub pending: Option<serde_json::Value>,
    pub effective_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoliciesResponse {
    pub policies: Vec<PolicyDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyLogEntryDto {
    pub id: i64,
    pub key: String,
    pub old_value: Option<serde_json::Value>,
    pub new_value: serde_json::Value,
    pub changed_by: Option<Uuid>,
    pub changed_at: DateTime<Utc>,
    pub effective_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyLogResponse {
    pub entries: Vec<PolicyLogEntryDto>,
}

// ----------------------------------------------------------- combat history

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RankDto {
    pub rank: i64,
    pub id: Uuid,
    pub name: String,
    pub wins: i64,
    pub losses: i64,
    pub score: i64,
    pub units_deployed: i64,
    pub units_lost: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CombatRankingResponse {
    pub scope: String,
    pub period: String,
    pub entries: Vec<RankDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CombatHistoryEntryDto {
    pub seq: i64,
    pub battle_id: Uuid,
    pub occurred_at: DateTime<Utc>,
    pub role: String,
    pub won: bool,
    pub opponent_player_id: Option<Uuid>,
    pub war_id: Option<Uuid>,
    pub siege_id: Option<Uuid>,
    pub homeland: bool,
    pub troops_in: serde_json::Value,
    pub troops_lost: serde_json::Value,
    pub plunder: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CombatHistoryResponse {
    pub entries: Vec<CombatHistoryEntryDto>,
}

/// A kingdom's record: the summary is public, `entries` only for members and
/// their allies (`detailed` says which one the caller received).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KingdomCombatResponse {
    pub summary: CombatStatsResponse,
    pub detailed: bool,
    pub entries: Vec<CombatHistoryEntryDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CombatStatsResponse {
    pub battles: i64,
    pub wins: i64,
    pub losses: i64,
    pub units_deployed: i64,
    pub units_lost: i64,
    pub homeland_battles: i64,
    pub siege_battles: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WarReportEntryDto {
    pub player_id: Option<Uuid>,
    pub kingdom_id: Option<Uuid>,
    pub battles: i64,
    pub wins: i64,
    pub units_deployed: i64,
    pub units_lost: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WarReportResponse {
    pub war_id: Uuid,
    pub participants: Vec<WarReportEntryDto>,
}

#[allow(dead_code)]
fn _types(_: AxialCoord, _: ResourceAmountsDto) {}

#[cfg(test)]
mod tests {
    use super::*;
    use tol_core::realtime::Order;

    #[test]
    fn live_messages_are_stable_json() {
        let order: LiveClientMessage = serde_json::from_str(
            r#"{"squad":"cavalry","action":{"type":"order","order":{"type":"retreat"}}}"#,
        )
        .unwrap();
        assert_eq!(
            order.action,
            Action::Order {
                order: Order::Retreat
            }
        );
        assert!(
            serde_json::from_str::<LiveClientMessage>(
                r#"{"squad":"dragon","action":{"type":"ability"}}"#
            )
            .is_err()
        );

        let waiting = serde_json::to_string(&LiveServerMessage::Waiting).unwrap();
        assert_eq!(waiting, r#"{"type":"waiting"}"#);
    }
}
