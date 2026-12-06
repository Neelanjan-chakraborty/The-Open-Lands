use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    ids::{BuildingId, PlayerId, QueueItemId},
    world::AxialCoord,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildingKind {
    Farm,
    Lumberyard,
    Quarry,
    Market,
    House,
    Storehouse,
    /// Frontier-only resource extractor with upkeep and a defensive effect.
    Outpost,
}

impl BuildingKind {
    pub const ALL: [Self; 7] = [
        Self::Farm,
        Self::Lumberyard,
        Self::Quarry,
        Self::Market,
        Self::House,
        Self::Storehouse,
        Self::Outpost,
    ];

    #[must_use]
    pub const fn code(self) -> i16 {
        match self {
            Self::Farm => 0,
            Self::Lumberyard => 1,
            Self::Quarry => 2,
            Self::Market => 3,
            Self::House => 4,
            Self::Storehouse => 5,
            Self::Outpost => 6,
        }
    }

    #[must_use]
    pub const fn from_code(code: i16) -> Option<Self> {
        match code {
            0 => Some(Self::Farm),
            1 => Some(Self::Lumberyard),
            2 => Some(Self::Quarry),
            3 => Some(Self::Market),
            4 => Some(Self::House),
            5 => Some(Self::Storehouse),
            6 => Some(Self::Outpost),
            _ => None,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Farm => "farm",
            Self::Lumberyard => "lumberyard",
            Self::Quarry => "quarry",
            Self::Market => "market",
            Self::House => "house",
            Self::Storehouse => "storehouse",
            Self::Outpost => "outpost",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueKind {
    Build,
    UpgradeBuilding,
    UpgradeSettlement,
}

impl QueueKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::UpgradeBuilding => "upgrade_building",
            Self::UpgradeSettlement => "upgrade_settlement",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "build" => Some(Self::Build),
            "upgrade_building" => Some(Self::UpgradeBuilding),
            "upgrade_settlement" => Some(Self::UpgradeSettlement),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Building {
    pub id: BuildingId,
    pub player_id: PlayerId,
    pub tile_id: i64,
    pub q: i32,
    pub r: i32,
    pub kind: BuildingKind,
    pub level: i32,
    pub created_at: DateTime<Utc>,
    pub builder_player_id: Option<PlayerId>,
    pub culture: Option<String>,
    /// A captured or damaged building produces less until repaired.
    pub damaged: bool,
    pub captured_from: Option<PlayerId>,
    pub captured_at: Option<DateTime<Utc>>,
    /// The natural resource under the building and how rich it is (for extractors).
    pub tile_resource: Option<crate::resources::ResourceKind>,
    pub richness: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueItem {
    pub id: QueueItemId,
    pub kind: QueueKind,
    pub building_kind: Option<BuildingKind>,
    pub building_id: Option<BuildingId>,
    pub coord: Option<AxialCoord>,
    pub target_level: i32,
    pub started_at: DateTime<Utc>,
    pub completes_at: DateTime<Utc>,
}
