use serde::{Deserialize, Serialize};

use crate::resources::ResourceKind;

/// Terrain classes used by the procedural world generator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerrainType {
    Plains,
    Forest,
    Mountains,
    Hills,
    Desert,
    River,
    Lake,
    Swamp,
    FertileLand,
    CoastalLand,
}

impl TerrainType {
    pub const ALL: [Self; 10] = [
        Self::Plains,
        Self::Forest,
        Self::Mountains,
        Self::Hills,
        Self::Desert,
        Self::River,
        Self::Lake,
        Self::Swamp,
        Self::FertileLand,
        Self::CoastalLand,
    ];

    /// Stable numeric code used by the database. Do not reorder without a migration.
    #[must_use]
    pub const fn code(self) -> i16 {
        match self {
            Self::Plains => 0,
            Self::Forest => 1,
            Self::Mountains => 2,
            Self::Hills => 3,
            Self::Desert => 4,
            Self::River => 5,
            Self::Lake => 6,
            Self::Swamp => 7,
            Self::FertileLand => 8,
            Self::CoastalLand => 9,
        }
    }

    #[must_use]
    pub const fn from_code(code: i16) -> Option<Self> {
        match code {
            0 => Some(Self::Plains),
            1 => Some(Self::Forest),
            2 => Some(Self::Mountains),
            3 => Some(Self::Hills),
            4 => Some(Self::Desert),
            5 => Some(Self::River),
            6 => Some(Self::Lake),
            7 => Some(Self::Swamp),
            8 => Some(Self::FertileLand),
            9 => Some(Self::CoastalLand),
            _ => None,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Plains => "plains",
            Self::Forest => "forest",
            Self::Mountains => "mountains",
            Self::Hills => "hills",
            Self::Desert => "desert",
            Self::River => "river",
            Self::Lake => "lake",
            Self::Swamp => "swamp",
            Self::FertileLand => "fertile_land",
            Self::CoastalLand => "coastal_land",
        }
    }

    #[must_use]
    pub const fn is_water(self) -> bool {
        matches!(self, Self::Lake | Self::River)
    }

    /// Water tiles and the open sea are not claimable starting territory.
    #[must_use]
    pub const fn is_claimable(self) -> bool {
        !self.is_water()
    }

    /// Short glyph for the development world inspector.
    #[must_use]
    pub const fn glyph(self) -> char {
        match self {
            Self::Plains => '.',
            Self::Forest => 'T',
            Self::Mountains => '^',
            Self::Hills => 'n',
            Self::Desert => '~',
            Self::River => '=',
            Self::Lake => '#',
            Self::Swamp => '%',
            Self::FertileLand => ',',
            Self::CoastalLand => 'c',
        }
    }

    /// Broad resource profile. Individual tiles additionally receive a
    /// deterministic richness value and may roll the secondary resource.
    #[must_use]
    pub const fn resource_profile(self) -> TerrainResourceProfile {
        match self {
            Self::Forest => TerrainResourceProfile {
                primary: Some(ResourceKind::Wood),
                secondary: Some(ResourceKind::Food),
                food_bonus: 0,
            },
            Self::Mountains => TerrainResourceProfile {
                primary: Some(ResourceKind::Stone),
                secondary: Some(ResourceKind::Gold),
                food_bonus: 0,
            },
            Self::Hills => TerrainResourceProfile {
                primary: Some(ResourceKind::Stone),
                secondary: Some(ResourceKind::Gold),
                food_bonus: 0,
            },
            Self::Desert => TerrainResourceProfile {
                primary: Some(ResourceKind::Gold),
                secondary: None,
                food_bonus: 0,
            },
            Self::River => TerrainResourceProfile {
                primary: Some(ResourceKind::Food),
                secondary: None,
                food_bonus: 2,
            },
            Self::Lake => TerrainResourceProfile {
                primary: Some(ResourceKind::Food),
                secondary: None,
                food_bonus: 2,
            },
            Self::Swamp => TerrainResourceProfile {
                primary: Some(ResourceKind::Wood),
                secondary: Some(ResourceKind::Food),
                food_bonus: 1,
            },
            Self::FertileLand => TerrainResourceProfile {
                primary: Some(ResourceKind::Food),
                secondary: Some(ResourceKind::Gold),
                food_bonus: 4,
            },
            Self::CoastalLand => TerrainResourceProfile {
                primary: Some(ResourceKind::Food),
                secondary: Some(ResourceKind::Gold),
                food_bonus: 1,
            },
            Self::Plains => TerrainResourceProfile {
                primary: Some(ResourceKind::Food),
                secondary: Some(ResourceKind::Wood),
                food_bonus: 1,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerrainResourceProfile {
    pub primary: Option<ResourceKind>,
    pub secondary: Option<ResourceKind>,
    pub food_bonus: u8,
}
