use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::Deserialize;
use tol_model::{ArmyId, AxialCoord, BattleId};
use tol_protocol::{
    ArmiesResponse, ArmyDto, ArmyResponse, BattleDto, BattlesResponse, DisbandResponse,
    MoveArmyRequest, MoveArmyResponse, RecruitRequest, ReinforceRequest,
};
use uuid::Uuid;

use crate::{auth::AuthUser, error::AppError, routes::economy::snapshot_dto, state::AppState};

pub async fn list(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<ArmiesResponse>, AppError> {
    let armies = state.world.list_armies(user.player_id).await?;
    Ok(Json(ArmiesResponse {
        armies: armies.into_iter().map(ArmyDto::from).collect(),
    }))
}

pub async fn recruit(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<RecruitRequest>,
) -> Result<(StatusCode, Json<ArmyResponse>), AppError> {
    request.validate().map_err(AppError::Validation)?;
    let outcome = state
        .world
        .recruit(user.player_id, request.name, request.troops)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(ArmyResponse {
            army: outcome.army.into(),
            economy: snapshot_dto(outcome.snapshot),
        }),
    ))
}

pub async fn reinforce(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(request): Json<ReinforceRequest>,
) -> Result<Json<ArmyResponse>, AppError> {
    let outcome = state
        .world
        .reinforce(user.player_id, ArmyId::from_uuid(id), request.troops)
        .await?;
    Ok(Json(ArmyResponse {
        army: outcome.army.into(),
        economy: snapshot_dto(outcome.snapshot),
    }))
}

pub async fn move_army(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(request): Json<MoveArmyRequest>,
) -> Result<Json<MoveArmyResponse>, AppError> {
    let army = state
        .world
        .move_army(
            user.player_id,
            ArmyId::from_uuid(id),
            AxialCoord::new(request.q, request.r),
        )
        .await?;
    Ok(Json(MoveArmyResponse { army: army.into() }))
}

pub async fn disband(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<DisbandResponse>, AppError> {
    let army_id = ArmyId::from_uuid(id);
    let snapshot = state.world.disband(user.player_id, army_id).await?;
    Ok(Json(DisbandResponse {
        army_id,
        economy: snapshot_dto(snapshot),
    }))
}

#[derive(Debug, Deserialize)]
pub struct BattleQuery {
    limit: Option<i64>,
}

pub async fn battles(
    State(state): State<AppState>,
    user: AuthUser,
    Query(query): Query<BattleQuery>,
) -> Result<Json<BattlesResponse>, AppError> {
    let reports = state
        .world
        .battles(user.player_id, query.limit.unwrap_or(20))
        .await?;
    Ok(Json(BattlesResponse {
        battles: reports
            .into_iter()
            .map(|report| BattleDto::from_report(report, user.player_id))
            .collect(),
    }))
}

pub async fn battle(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<BattleDto>, AppError> {
    let report = state
        .world
        .battle(user.player_id, BattleId::from_uuid(id))
        .await?;
    Ok(Json(BattleDto::from_report(report, user.player_id)))
}
