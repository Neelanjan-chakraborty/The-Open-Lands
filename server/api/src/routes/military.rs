use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::Deserialize;
use tol_model::{ArmyId, AxialCoord, BattleId};
use tol_protocol::{
    ArmiesResponse, ArmyDto, BattleDto, BattlesResponse, DisbandResponse, MergeArmyRequest,
    MoveArmyRequest, MoveArmyResponse, TrainRequest, TrainingBatchDto, TrainingResponse,
};
use tol_world::TrainingOutcome;
use uuid::Uuid;

use crate::{
    auth::AuthUser,
    error::AppError,
    routes::economy::{amounts, snapshot_dto},
    state::AppState,
};

pub async fn list(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<ArmiesResponse>, AppError> {
    let armies = state.world.list_armies(user.player_id).await?;
    Ok(Json(ArmiesResponse {
        armies: armies.into_iter().map(ArmyDto::from).collect(),
    }))
}

pub async fn train(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<TrainRequest>,
) -> Result<(StatusCode, Json<TrainingResponse>), AppError> {
    let outcome = state
        .world
        .train(user.player_id, request.kind, request.batches)
        .await?;
    Ok((StatusCode::CREATED, Json(training_response(outcome))))
}

pub async fn training(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<TrainingResponse>, AppError> {
    let outcome = state.world.training_queue(user.player_id).await?;
    Ok(Json(training_response(outcome)))
}

pub async fn cancel_training(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<TrainingResponse>, AppError> {
    let outcome = state.world.cancel_training(user.player_id, id).await?;
    Ok(Json(training_response(outcome)))
}

fn training_response(outcome: TrainingOutcome) -> TrainingResponse {
    TrainingResponse {
        queue: outcome
            .queue
            .into_iter()
            .map(|batch| TrainingBatchDto {
                id: batch.id,
                building_id: batch.building_id,
                building_kind: batch.building_kind,
                q: batch.q,
                r: batch.r,
                kind: batch.kind,
                troops: batch.troops,
                cost: amounts(batch.cost),
                starts_at: batch.starts_at,
                completes_at: batch.completes_at,
            })
            .collect(),
        slots: outcome.slots,
        economy: snapshot_dto(outcome.snapshot),
    }
}

pub async fn merge(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(request): Json<MergeArmyRequest>,
) -> Result<Json<MoveArmyResponse>, AppError> {
    let army = state
        .world
        .merge_armies(user.player_id, ArmyId::from_uuid(id), request.into)
        .await?;
    Ok(Json(MoveArmyResponse { army: army.into() }))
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
