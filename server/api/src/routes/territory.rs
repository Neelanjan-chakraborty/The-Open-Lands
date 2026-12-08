use axum::{Json, extract::State, http::StatusCode};
use chrono::{TimeDelta, Utc};
use tol_model::AxialCoord;
use tol_protocol::{
    ClaimTileRequest, ClaimTileResponse, FoundSettlementRequest, FoundSettlementResponse,
    SettlementDto, TerritoryResponse, TileDto, territory::MAX_SETTLEMENT_NAME_LEN,
};

use crate::{
    auth::AuthUser, error::AppError, resources::ensure_resources, routes::auth::load_profile,
    state::AppState,
};

pub async fn found_settlement(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<FoundSettlementRequest>,
) -> Result<(StatusCode, Json<FoundSettlementResponse>), AppError> {
    request.validate().map_err(AppError::Validation)?;

    let profile = load_profile(&state.pool, user.player_id).await?;
    let name = request
        .normalized_name()
        .unwrap_or_else(|| default_settlement_name(&profile.civilization));
    let coord = match (request.q, request.r) {
        (Some(q), Some(r)) => Some(AxialCoord::new(q, r)),
        _ => None,
    };
    let protected_until = Utc::now() + TimeDelta::hours(state.config.protection.beginner_hours);

    let outcome = state
        .world
        .found_settlement(user.player_id, name, coord, protected_until)
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(FoundSettlementResponse {
            settlement: outcome.settlement.into(),
            granted_tiles: outcome
                .granted_tiles
                .into_iter()
                .map(TileDto::from_tile)
                .collect(),
            protected_until: outcome.protected_until,
        }),
    ))
}

pub async fn my_settlement(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<SettlementDto>, AppError> {
    let settlement = state
        .world
        .settlement(user.player_id)
        .await?
        .ok_or_else(|| AppError::NotFound("settlement not found".to_string()))?;
    Ok(Json(settlement.into()))
}

pub async fn claim_tile(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<ClaimTileRequest>,
) -> Result<Json<ClaimTileResponse>, AppError> {
    ensure_resources(
        &state.pool,
        user.player_id,
        state.world.record().id,
        &state.config.economy,
    )
    .await?;

    let outcome = state
        .world
        .claim_tile(user.player_id, AxialCoord::new(request.q, request.r))
        .await?;

    Ok(Json(ClaimTileResponse {
        tile: TileDto::from_tile(outcome.tile),
        gold_spent: outcome.gold_spent,
        gold_remaining: outcome.gold_remaining,
        distance_from_supply: outcome.distance_from_supply,
    }))
}

pub async fn claim_hive(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<tol_protocol::territory::ClaimHiveRequest>,
) -> Result<Json<tol_protocol::territory::ClaimHiveResponse>, AppError> {
    ensure_resources(
        &state.pool,
        user.player_id,
        state.world.record().id,
        &state.config.economy,
    )
    .await?;

    let outcome = state
        .world
        .claim_hive(user.player_id, AxialCoord::new(request.q, request.r))
        .await?;

    Ok(Json(tol_protocol::territory::ClaimHiveResponse {
        tiles: outcome.tiles.into_iter().map(TileDto::from_tile).collect(),
        gold_spent: outcome.gold_spent,
        gold_remaining: outcome.gold_remaining,
        saved: outcome.saved,
    }))
}

pub async fn territory(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<TerritoryResponse>, AppError> {
    let tiles = state.world.territory(user.player_id).await?;
    let total = tiles.len();
    Ok(Json(TerritoryResponse {
        tiles: tiles.into_iter().map(TileDto::from_tile).collect(),
        total,
    }))
}

fn default_settlement_name(civilization: &str) -> String {
    let candidate = format!("{civilization} Capital");
    if candidate.chars().count() <= MAX_SETTLEMENT_NAME_LEN {
        candidate
    } else {
        civilization.chars().take(MAX_SETTLEMENT_NAME_LEN).collect()
    }
}
