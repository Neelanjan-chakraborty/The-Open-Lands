//! Wire types for provinces, sieges, homelands, kingdoms, wars, treaties and
//! the chronicle. Rows are never serialized directly.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tol_model::{KingdomRole, PlayerId, ProvinceStatus, SiegeKind, SiegeStatus, TreatyTerms};
use uuid::Uuid;

use crate::{FieldError, military::CoordDto};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OwnerCountDto {
    pub player_id: Uuid,
    pub tiles: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiegeDto {
    pub id: Uuid,
    pub province: CoordDto,
    pub kind: SiegeKind,
    pub status: SiegeStatus,
    pub attacker_player_id: Uuid,
    pub defender_player_id: Uuid,
    pub war_id: Uuid,
    pub pressure: i32,
    pub started_at: DateTime<Utc>,
    pub occupation_ends_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProvinceDto {
    pub center: CoordDto,
    pub status: ProvinceStatus,
    pub controller_player_id: Option<Uuid>,
    pub kingdom_id: Option<Uuid>,
    pub governor_player_id: Option<Uuid>,
    pub previous_controller_player_id: Option<Uuid>,
    pub restitution_player_id: Option<Uuid>,
    pub restitution_until: Option<DateTime<Utc>>,
    pub strategic_value: i32,
    pub owners: Vec<OwnerCountDto>,
    pub siege: Option<SiegeDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProvincesResponse {
    pub provinces: Vec<ProvinceDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomelandDto {
    pub tiles: Vec<CoordDto>,
    pub shield_until: Option<DateTime<Utc>>,
    pub occupation: Option<SiegeDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartSiegeRequest {
    /// Centre tile of the province.
    pub q: i32,
    pub r: i32,
    pub kind: SiegeKind,
    pub target_player_id: Option<PlayerId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiegesResponse {
    pub sieges: Vec<SiegeDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AbandonRequest {
    pub q: i32,
    pub r: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChronicleEntryDto {
    pub id: i64,
    pub kind: String,
    pub q: Option<i32>,
    pub r: Option<i32>,
    pub actor_player_id: Option<Uuid>,
    pub from_player_id: Option<Uuid>,
    pub to_player_id: Option<Uuid>,
    pub narrative: String,
    pub occurred_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChronicleResponse {
    pub entries: Vec<ChronicleEntryDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemberDto {
    pub player_id: Uuid,
    pub role: KingdomRole,
    pub joined_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverlordDto {
    pub kingdom_id: Uuid,
    pub tribute_percent: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KingdomDto {
    pub id: Uuid,
    pub name: String,
    pub ruler_player_id: Uuid,
    pub status: String,
    pub founded_at: DateTime<Utc>,
    pub war_exhaustion: i32,
    pub members: Vec<MemberDto>,
    pub overlord: Option<OverlordDto>,
    pub vassals: Vec<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateKingdomRequest {
    pub name: String,
}

impl CreateKingdomRequest {
    pub fn validate(&self) -> Result<(), Vec<FieldError>> {
        let name = self.name.trim();
        if (3..=32).contains(&name.chars().count())
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || " -'".contains(c))
        {
            Ok(())
        } else {
            Err(vec![FieldError::new(
                "name",
                "kingdom names are 3-32 letters, digits, spaces, - or '",
            )])
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InviteRequest {
    pub player_id: PlayerId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppointGovernorRequest {
    pub player_id: PlayerId,
    /// Optionally also assign the governor to the province with this centre.
    pub province: Option<CoordDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeclareWarRequest {
    pub target_player_id: PlayerId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WarDto {
    pub id: Uuid,
    pub declarer_player_id: Uuid,
    pub target_player_id: Uuid,
    pub declarer_kingdom_id: Option<Uuid>,
    pub target_kingdom_id: Option<Uuid>,
    pub declared_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub extended: bool,
    pub truce_until: DateTime<Utc>,
    pub ended_early_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WarsResponse {
    pub wars: Vec<WarDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProposeTreatyRequest {
    pub war_id: Uuid,
    pub terms: TreatyTerms,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreatyDto {
    pub id: Uuid,
    pub war_id: Option<Uuid>,
    pub kind: String,
    pub proposer_player_id: Uuid,
    pub target_player_id: Uuid,
    pub terms: serde_json::Value,
    pub status: String,
    pub proposed_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreatiesResponse {
    pub treaties: Vec<TreatyDto>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kingdom_names_are_validated() {
        assert!(
            CreateKingdomRequest {
                name: "Avaris".into()
            }
            .validate()
            .is_ok()
        );
        assert!(
            CreateKingdomRequest { name: "ab".into() }
                .validate()
                .is_err()
        );
        assert!(
            CreateKingdomRequest {
                name: "<script>".into()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn treaty_terms_round_trip() {
        let terms: TreatyTerms =
            serde_json::from_str(r#"{"kind":"cession","from":"proposer","provinces":[[3,4]]}"#)
                .unwrap();
        assert_eq!(
            serde_json::from_str::<TreatyTerms>(&serde_json::to_string(&terms).unwrap()).unwrap(),
            terms
        );
        assert!(serde_json::from_str::<TreatyTerms>(r#"{"kind":"conquer_everything"}"#).is_err());
    }
}
