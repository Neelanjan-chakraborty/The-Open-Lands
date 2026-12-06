use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tol_model::{Army, ArmyId, ArmyStatus, BattleId, BattleReport, PlayerId, Troops};

use crate::{FieldError, economy::EconomySnapshotResponse, economy::ResourceAmountsDto};

pub const MAX_ARMY_NAME_LEN: usize = 32;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoordDto {
    pub q: i32,
    pub r: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArmyDto {
    pub id: ArmyId,
    pub name: String,
    pub troops: Troops,
    pub q: i32,
    pub r: i32,
    pub status: ArmyStatus,
    pub destination: Option<CoordDto>,
    pub departed_at: Option<DateTime<Utc>>,
    pub arrives_at: Option<DateTime<Utc>>,
    pub ready_at: DateTime<Utc>,
}

impl From<Army> for ArmyDto {
    fn from(army: Army) -> Self {
        Self {
            id: army.id,
            name: army.name,
            troops: army.troops,
            q: army.coord.q,
            r: army.coord.r,
            status: army.status,
            destination: army.destination.map(|coord| CoordDto {
                q: coord.q,
                r: coord.r,
            }),
            departed_at: army.departed_at,
            arrives_at: army.arrives_at,
            ready_at: army.ready_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecruitRequest {
    pub name: Option<String>,
    pub troops: Troops,
}

impl RecruitRequest {
    pub fn validate(&self) -> Result<(), Vec<FieldError>> {
        let mut errors = Vec::new();
        if let Some(name) = &self.name {
            let name = name.trim();
            if name.is_empty()
                || name.chars().count() > MAX_ARMY_NAME_LEN
                || !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || " -'".contains(c))
            {
                errors.push(FieldError::new(
                    "name",
                    format!(
                        "army name must be 1-{MAX_ARMY_NAME_LEN} letters, digits, spaces, - or '"
                    ),
                ));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReinforceRequest {
    pub troops: Troops,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoveArmyRequest {
    pub q: i32,
    pub r: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArmiesResponse {
    pub armies: Vec<ArmyDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArmyResponse {
    pub army: ArmyDto,
    pub economy: EconomySnapshotResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoveArmyResponse {
    pub army: ArmyDto,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisbandResponse {
    pub army_id: ArmyId,
    pub economy: EconomySnapshotResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BattleDto {
    pub id: BattleId,
    pub role: BattleRole,
    pub attacker_player_id: PlayerId,
    pub defender_player_id: Option<PlayerId>,
    pub attacker_army_id: ArmyId,
    pub q: i32,
    pub r: i32,
    pub occurred_at: DateTime<Utc>,
    pub seed: i64,
    pub variance_percent: i64,
    pub terrain_defense_percent: i64,
    pub fortification_percent: i64,
    pub attacker_troops: Troops,
    pub defender_troops: Troops,
    pub militia: Troops,
    pub attacker_strength: i64,
    pub defender_strength: i64,
    pub attacker_wins: bool,
    pub attacker_loss_percent: i64,
    pub defender_loss_percent: i64,
    pub attacker_losses: Troops,
    pub defender_losses: Troops,
    pub tile_captured: bool,
    pub mode: String,
    pub ticks: i64,
    pub settlement_fell: bool,
    pub siege_breaches: i64,
    pub plunder: ResourceAmountsDto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BattleRole {
    Attacker,
    Defender,
}

impl BattleDto {
    #[must_use]
    pub fn from_report(report: BattleReport, viewer: PlayerId) -> Self {
        let role = if report.attacker_player_id == viewer {
            BattleRole::Attacker
        } else {
            BattleRole::Defender
        };
        Self {
            id: report.id,
            role,
            attacker_player_id: report.attacker_player_id,
            defender_player_id: report.defender_player_id,
            attacker_army_id: report.attacker_army_id,
            q: report.coord.q,
            r: report.coord.r,
            occurred_at: report.occurred_at,
            seed: report.seed,
            variance_percent: report.variance_percent,
            terrain_defense_percent: report.terrain_defense_percent,
            fortification_percent: report.fortification_percent,
            attacker_troops: report.attacker_troops,
            defender_troops: report.defender_troops,
            militia: report.militia,
            attacker_strength: report.attacker_strength,
            defender_strength: report.defender_strength,
            attacker_wins: report.attacker_wins,
            attacker_loss_percent: report.attacker_loss_percent,
            defender_loss_percent: report.defender_loss_percent,
            attacker_losses: report.attacker_losses,
            defender_losses: report.defender_losses,
            tile_captured: report.tile_captured,
            mode: report.mode,
            ticks: report.ticks,
            settlement_fell: report.settlement_fell,
            siege_breaches: report.siege_breaches,
            plunder: ResourceAmountsDto {
                food: report.plunder[0],
                wood: report.plunder[1],
                stone: report.plunder[2],
                gold: report.plunder[3],
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BattlesResponse {
    pub battles: Vec<BattleDto>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn army_names_are_validated() {
        let request = |name: Option<&str>| RecruitRequest {
            name: name.map(ToString::to_string),
            troops: Troops::new(1, 0, 0),
        };
        assert!(request(None).validate().is_ok());
        assert!(request(Some("Vanguard")).validate().is_ok());
        assert!(request(Some("")).validate().is_err());
        assert!(request(Some("<b>")).validate().is_err());
        assert!(request(Some(&"x".repeat(33))).validate().is_err());
    }
}
