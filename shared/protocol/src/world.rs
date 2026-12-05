use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use tol_model::{KingdomId, PlayerId, ResourceKind, TerrainType, WorldId, WorldTile};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldInfoResponse {
    pub world_id: WorldId,
    pub name: String,
    pub seed: i64,
    pub width: i32,
    pub height: i32,
    pub chunk_size: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TileDto {
    pub tile_id: i64,
    pub q: i32,
    pub r: i32,
    pub terrain: TerrainType,
    pub resource: Option<ResourceKind>,
    pub richness: u8,
    pub owner_player_id: Option<PlayerId>,
    pub kingdom_id: Option<KingdomId>,
    pub explored: bool,
    pub protected_until: Option<DateTime<Utc>>,
}

impl TileDto {
    #[must_use]
    pub fn from_tile(tile: WorldTile) -> Self {
        Self {
            tile_id: tile.id,
            q: tile.q,
            r: tile.r,
            terrain: tile.terrain,
            resource: tile.resource,
            richness: tile.richness,
            owner_player_id: tile.owner_player_id,
            kingdom_id: tile.kingdom_id,
            explored: tile.explored,
            protected_until: tile.protected_until,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkResponse {
    pub world_id: WorldId,
    pub cx: i32,
    pub cy: i32,
    pub chunk_size: i32,
    pub tiles: Vec<TileDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkBatchResponse {
    pub world_id: WorldId,
    pub chunk_size: i32,
    pub chunks: Vec<ChunkResponse>,
}
