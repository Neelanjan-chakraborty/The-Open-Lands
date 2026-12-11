use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    ids::{ArmyId, BattleId, PlayerId},
    resources::ResourceKind,
    world::AxialCoord,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitKind {
    Spearman,
    Archer,
    Cavalry,
}

impl UnitKind {
    pub const ALL: [Self; 3] = [Self::Spearman, Self::Archer, Self::Cavalry];

    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Spearman => 0,
            Self::Archer => 1,
            Self::Cavalry => 2,
        }
    }

    /// Stable storage code (the index).
    #[must_use]
    pub const fn code(self) -> i16 {
        self.index() as i16
    }

    #[must_use]
    pub const fn from_code(code: i16) -> Option<Self> {
        match code {
            0 => Some(Self::Spearman),
            1 => Some(Self::Archer),
            2 => Some(Self::Cavalry),
            _ => None,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Spearman => "spearman",
            Self::Archer => "archer",
            Self::Cavalry => "cavalry",
        }
    }
}

/// Unit counts by kind. Counts are never negative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Troops {
    pub spearmen: i32,
    pub archers: i32,
    pub cavalry: i32,
}

impl Troops {
    #[must_use]
    pub const fn new(spearmen: i32, archers: i32, cavalry: i32) -> Self {
        Self {
            spearmen,
            archers,
            cavalry,
        }
    }

    #[must_use]
    pub const fn get(&self, kind: UnitKind) -> i32 {
        match kind {
            UnitKind::Spearman => self.spearmen,
            UnitKind::Archer => self.archers,
            UnitKind::Cavalry => self.cavalry,
        }
    }

    pub fn set(&mut self, kind: UnitKind, value: i32) {
        match kind {
            UnitKind::Spearman => self.spearmen = value,
            UnitKind::Archer => self.archers = value,
            UnitKind::Cavalry => self.cavalry = value,
        }
    }

    #[must_use]
    pub const fn total(&self) -> i64 {
        self.spearmen as i64 + self.archers as i64 + self.cavalry as i64
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.total() == 0
    }

    /// `count` units of one kind and nothing else.
    #[must_use]
    pub fn of(kind: UnitKind, count: i32) -> Self {
        let mut troops = Self::default();
        troops.set(kind, count);
        troops
    }

    #[must_use]
    pub const fn is_valid(&self) -> bool {
        self.spearmen >= 0 && self.archers >= 0 && self.cavalry >= 0
    }

    #[must_use]
    pub const fn contains(&self, other: &Self) -> bool {
        self.spearmen >= other.spearmen
            && self.archers >= other.archers
            && self.cavalry >= other.cavalry
    }

    #[must_use]
    pub const fn plus(&self, other: &Self) -> Self {
        Self::new(
            self.spearmen + other.spearmen,
            self.archers + other.archers,
            self.cavalry + other.cavalry,
        )
    }

    #[must_use]
    pub const fn minus(&self, other: &Self) -> Self {
        Self::new(
            self.spearmen - other.spearmen,
            self.archers - other.archers,
            self.cavalry - other.cavalry,
        )
    }

    /// Losses when `percent` of every unit kind is killed (rounded down).
    #[must_use]
    pub fn losses(&self, percent: i64) -> Self {
        let lose = |count: i32| {
            i32::try_from(i64::from(count) * percent.clamp(0, 100) / 100).unwrap_or(count)
        };
        Self::new(lose(self.spearmen), lose(self.archers), lose(self.cavalry))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArmyStatus {
    Idle,
    Moving,
    /// Frozen inside an open real-time battle.
    Fighting,
}

impl ArmyStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Moving => "moving",
            Self::Fighting => "fighting",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "idle" => Some(Self::Idle),
            "moving" => Some(Self::Moving),
            "fighting" => Some(Self::Fighting),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Army {
    pub id: ArmyId,
    pub player_id: PlayerId,
    pub name: String,
    pub troops: Troops,
    /// Current tile, or the departure tile while moving.
    pub coord: AxialCoord,
    pub status: ArmyStatus,
    pub destination: Option<AxialCoord>,
    pub departed_at: Option<DateTime<Utc>>,
    pub arrives_at: Option<DateTime<Utc>>,
    /// The army cannot be ordered to move before this instant.
    pub ready_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// Everything needed to replay a battle deterministically.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BattleReport {
    pub id: BattleId,
    pub attacker_player_id: PlayerId,
    pub defender_player_id: Option<PlayerId>,
    pub attacker_army_id: ArmyId,
    pub coord: AxialCoord,
    pub occurred_at: DateTime<Utc>,
    pub seed: i64,
    pub terrain_defense_percent: i64,
    pub fortification_percent: i64,
    pub variance_percent: i64,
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
    /// `auto` (legacy instant math), `sim` (headless engine) or `live` (human-commanded).
    pub mode: String,
    pub ticks: i64,
    /// Human commands as `(tick, command)` JSON; with the inputs they replay the battle.
    pub commands: serde_json::Value,
    /// The defending settlement was razed by this battle.
    pub settlement_fell: bool,
    /// Breaches the settlement had after this battle (0 for non-settlements).
    pub siege_breaches: i64,
    pub plunder: [i64; 4],
}

#[must_use]
pub fn plunder_of(values: [i64; 4]) -> Vec<(ResourceKind, i64)> {
    ResourceKind::ALL
        .iter()
        .map(|kind| (*kind, values[kind.index()]))
        .collect()
}
