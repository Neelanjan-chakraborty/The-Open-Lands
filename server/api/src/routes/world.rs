use axum::{
    Json,
    extract::{Query, State},
};
use serde::Deserialize;
use tol_model::{AxialCoord, ChunkCoord, WorldChunk, WorldTile};
use tol_protocol::{
    ChunkBatchResponse, ChunkResponse, FieldError, TileDto, WorldInfoResponse,
};
use tol_world::WorldError;

use crate::{auth::AuthUser, error::AppError, state::AppState};

const MAX_CHUNK_RADIUS: i32 = 1;

#[derive(Debug, Deserialize)]
pub struct ChunkQuery {
    pub cx: i32,
    pub cy: i32,
    #[serde(default)]
    pub radius: i32,
}

#[derive(Debug, Deserialize)]
pub struct TileQuery {
    pub q: i32,
    pub r: i32,
}

pub async fn world_info(
    State(state): State<AppState>,
    _user: AuthUser,
) -> Json<WorldInfoResponse> {
    let world = state.world.record();
    Json(WorldInfoResponse {
        world_id: world.world_id(),
        name: world.name.clone(),
        seed: world.seed,
        width: world.width,
        height: world.height,
        chunk_size: world.chunk_size,
    })
}

pub async fn chunks(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(query): Query<ChunkQuery>,
) -> Result<Json<ChunkBatchResponse>, AppError> {
    if !(0..=MAX_CHUNK_RADIUS).contains(&query.radius) {
        return Err(AppError::Validation(vec![FieldError::new(
            "radius",
            format!("radius must be between 0 and {MAX_CHUNK_RADIUS}"),
        )]));
    }

    let world = state.world.record();
    let chunk_size = world.chunk_size;
    let mut chunks = Vec::new();
    for dx in -query.radius..=query.radius {
        for dy in -query.radius..=query.radius {
            let coord = ChunkCoord::new(query.cx + dx, query.cy + dy);
            match state.world.chunk(coord).await {
                Ok(chunk) => chunks.push(chunk_dto(chunk, chunk_size)),
                Err(WorldError::ChunkOutOfBounds { .. }) => continue,
                Err(error) => return Err(AppError::from(error)),
            }
        }
    }

    Ok(Json(ChunkBatchResponse {
        world_id: world.world_id(),
        chunk_size,
        chunks,
    }))
}

pub async fn tile(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(query): Query<TileQuery>,
) -> Result<Json<TileDto>, AppError> {
    let tile = state
        .world
        .tile(AxialCoord::new(query.q, query.r))
        .await?;
    Ok(Json(tile_dto(tile)))
}

fn chunk_dto(chunk: WorldChunk, chunk_size: i32) -> ChunkResponse {
    let tiles = chunk.tiles.into_iter().map(tile_dto).collect();
    ChunkResponse {
        world_id: chunk.world_id,
        cx: chunk.coord.x,
        cy: chunk.coord.y,
        chunk_size,
        tiles,
    }
}

fn tile_dto(tile: WorldTile) -> TileDto {
    TileDto {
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
