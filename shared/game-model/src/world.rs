use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    ids::{KingdomId, PlayerId, WorldId},
    resources::ResourceKind,
    terrain::TerrainType,
};

/// Axial hex coordinate (q, r). The implicit third cube axis is s = -q - r.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AxialCoord {
    pub q: i32,
    pub r: i32,
}

impl AxialCoord {
    #[must_use]
    pub const fn new(q: i32, r: i32) -> Self {
        Self { q, r }
    }

    #[must_use]
    pub const fn s(self) -> i32 {
        -self.q - self.r
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChunkCoord {
    pub x: i32,
    pub y: i32,
}

impl ChunkCoord {
    #[must_use]
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct World {
    pub id: WorldId,
    pub name: String,
    pub seed: i64,
    pub width: i32,
    pub height: i32,
    pub chunk_size: i32,
    pub created_at: DateTime<Utc>,
}

/// One persisted world tile. Terrain content is deterministic from the world
/// seed; mutable ownership and protection state live in this row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldTile {
    pub id: i64,
    pub world_id: WorldId,
    pub q: i32,
    pub r: i32,
    pub chunk_x: i32,
    pub chunk_y: i32,
    pub terrain: TerrainType,
    pub resource: Option<ResourceKind>,
    pub richness: u8,
    pub owner_player_id: Option<PlayerId>,
    pub kingdom_id: Option<KingdomId>,
    pub explored: bool,
    pub protected_until: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldChunk {
    pub world_id: WorldId,
    pub coord: ChunkCoord,
    pub generated_at: DateTime<Utc>,
    pub tiles: Vec<WorldTile>,
}
