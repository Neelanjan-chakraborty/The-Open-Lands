use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use tol_config::ResourceCost;
use tol_model::{AxialCoord, BuildingId, QueueItemId};
use tol_protocol::{
    BuildRequest, BuildingDto, BuildingsResponse, CancelConstructionResponse, CollectResponse,
    ConstructionQueueResponse, ConstructionResponse, DemolishResponse, EconomySnapshotResponse,
    FieldError, PopulationDto, QueueItemDto, RelocateRequest, ResourceAmountsDto,
    ResourceInventoryResponse, ResourceStockDto,
};
use tol_world::{CommandOutcome, EconomySnapshot};
use uuid::Uuid;

use crate::{auth::AuthUser, error::AppError, state::AppState};

pub async fn snapshot(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<EconomySnapshotResponse>, AppError> {
    let snapshot = state.world.economy_snapshot(user.player_id).await?;
    Ok(Json(snapshot.into_dto()))
}

pub async fn resources(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<ResourceInventoryResponse>, AppError> {
    let snapshot = state.world.economy_snapshot(user.player_id).await?;
    Ok(Json(ResourceInventoryResponse {
        resources: snapshot.into_dto().resources,
    }))
}

pub async fn collect(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<CollectResponse>, AppError> {
    let outcome = state.world.collect(user.player_id).await?;
    Ok(Json(CollectResponse {
        gained: amounts(outcome.gained),
        economy: outcome.snapshot.into_dto(),
    }))
}

pub async fn buildings(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<BuildingsResponse>, AppError> {
    let snapshot = state.world.economy_snapshot(user.player_id).await?;
    Ok(Json(BuildingsResponse {
        buildings: snapshot
            .buildings
            .into_iter()
            .map(BuildingDto::from)
            .collect(),
    }))
}

pub async fn construction(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<ConstructionQueueResponse>, AppError> {
    let snapshot = state.world.economy_snapshot(user.player_id).await?;
    Ok(Json(ConstructionQueueResponse {
        queue: snapshot.queue.into_iter().map(QueueItemDto::from).collect(),
    }))
}

pub async fn build(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<BuildRequest>,
) -> Result<(StatusCode, Json<ConstructionResponse>), AppError> {
    let outcome = state
        .world
        .queue_build(
            user.player_id,
            AxialCoord::new(request.q, request.r),
            request.kind,
        )
        .await?;
    Ok((StatusCode::CREATED, Json(construction_response(outcome))))
}

pub async fn upgrade_building(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<ConstructionResponse>), AppError> {
    let outcome = state
        .world
        .queue_upgrade_building(user.player_id, BuildingId::from_uuid(id))
        .await?;
    Ok((StatusCode::CREATED, Json(construction_response(outcome))))
}

pub async fn repair_building(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<ConstructionResponse>), AppError> {
    let outcome = state
        .world
        .queue_repair(user.player_id, BuildingId::from_uuid(id))
        .await?;
    Ok((StatusCode::CREATED, Json(construction_response(outcome))))
}

pub async fn move_building(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(request): Json<tol_protocol::economy::MoveBuildingRequest>,
) -> Result<Json<EconomySnapshotResponse>, AppError> {
    let snapshot = state
        .world
        .move_building(
            user.player_id,
            BuildingId::from_uuid(id),
            AxialCoord::new(request.q, request.r),
        )
        .await?;
    Ok(Json(snapshot.into_dto()))
}

pub async fn upgrade_settlement(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<(StatusCode, Json<ConstructionResponse>), AppError> {
    let outcome = state.world.queue_upgrade_settlement(user.player_id).await?;
    Ok((StatusCode::CREATED, Json(construction_response(outcome))))
}

pub async fn cancel(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<CancelConstructionResponse>, AppError> {
    let id = id.parse::<Uuid>().map_err(|_| {
        AppError::Validation(vec![FieldError::new("id", "invalid construction id")])
    })?;
    let outcome = state
        .world
        .cancel_construction(user.player_id, QueueItemId::from_uuid(id))
        .await?;
    Ok(Json(CancelConstructionResponse {
        item_id: outcome.item_id,
        refunded: amounts(outcome.refunded),
        economy: outcome.snapshot.into_dto(),
    }))
}

fn construction_response(outcome: CommandOutcome) -> ConstructionResponse {
    ConstructionResponse {
        item: outcome.item.into(),
        economy: outcome.snapshot.into_dto(),
    }
}

pub(crate) fn amounts(cost: ResourceCost) -> ResourceAmountsDto {
    ResourceAmountsDto {
        food: cost.food,
        wood: cost.wood,
        stone: cost.stone,
        gold: cost.gold,
    }
}

trait IntoDto {
    fn into_dto(self) -> EconomySnapshotResponse;
}

impl IntoDto for EconomySnapshot {
    fn into_dto(self) -> EconomySnapshotResponse {
        EconomySnapshotResponse {
            server_time: self.server_time,
            settlement_level: self.settlement_level,
            max_settlement_level: self.max_settlement_level,
            resources: self
                .stocks
                .into_iter()
                .map(|stock| ResourceStockDto {
                    resource: stock.resource,
                    amount: stock.amount,
                    capacity: stock.capacity,
                    production_per_hour: stock.production_per_hour,
                    updated_at: stock.updated_at,
                })
                .collect(),
            population: PopulationDto {
                capacity: self.population_cap,
                used: self.population_used,
                free: (self.population - self.population_used).max(0),
                current: self.population,
            },
            happiness: self.happiness,
            production_multiplier_percent: self.production_multiplier_percent,
            supply_bonus: self.supply_bonus,
            buildings: self.buildings.into_iter().map(BuildingDto::from).collect(),
            queue: self.queue.into_iter().map(QueueItemDto::from).collect(),
            refuge_until: self.refuge_until,
            refuge_relocations: self.refuge_relocations,
            held: amounts(self.held),
        }
    }
}

pub async fn demolish(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<DemolishResponse>, AppError> {
    let outcome = state
        .world
        .demolish_building(user.player_id, BuildingId::from_uuid(id))
        .await?;
    Ok(Json(DemolishResponse {
        building_id: BuildingId::from_uuid(id),
        refunded: amounts(outcome.refunded),
        economy: outcome.snapshot.into_dto(),
    }))
}

pub fn snapshot_dto(snapshot: EconomySnapshot) -> EconomySnapshotResponse {
    snapshot.into_dto()
}

pub async fn relocate(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<RelocateRequest>,
) -> Result<Json<EconomySnapshotResponse>, AppError> {
    let snapshot = state
        .world
        .relocate_settlement(user.player_id, AxialCoord::new(request.q, request.r))
        .await?;
    Ok(Json(snapshot.into_dto()))
}

pub async fn collect_claims(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<CollectResponse>, AppError> {
    let outcome = state.world.collect_held(user.player_id).await?;
    Ok(Json(CollectResponse {
        gained: amounts(outcome.gained),
        economy: outcome.snapshot.into_dto(),
    }))
}

pub async fn harvest(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<tol_protocol::harvest::HarvestRequest>,
) -> Result<Json<CollectResponse>, AppError> {
    let outcome = state
        .world
        .harvest(
            user.player_id,
            tol_model::AxialCoord::new(request.q, request.r),
            request.prop,
        )
        .await?;
    Ok(Json(CollectResponse {
        gained: amounts(outcome.gained),
        economy: outcome.snapshot.into_dto(),
    }))
}

#[derive(serde::Deserialize)]
pub struct DepletedQuery {
    q: Option<i32>,
    r: Option<i32>,
    radius: Option<i32>,
}

pub async fn depleted_props(
    State(state): State<AppState>,
    _user: AuthUser,
    axum::extract::Query(query): axum::extract::Query<DepletedQuery>,
) -> Result<Json<tol_protocol::harvest::DepletedPropsResponse>, AppError> {
    let rows = state
        .world
        .depleted_props(
            tol_model::AxialCoord::new(query.q.unwrap_or(0), query.r.unwrap_or(0)),
            query.radius.unwrap_or(12),
        )
        .await?;
    Ok(Json(tol_protocol::harvest::DepletedPropsResponse {
        props: rows
            .into_iter()
            .map(|p| tol_protocol::harvest::DepletedPropDto {
                q: p.q,
                r: p.r,
                prop: p.index,
                respawn_at: p.respawn_at,
            })
            .collect(),
    }))
}

pub async fn traffic(
    State(state): State<AppState>,
    _user: AuthUser,
    axum::extract::Query(query): axum::extract::Query<DepletedQuery>,
) -> Result<Json<tol_protocol::harvest::TrafficResponse>, AppError> {
    let rows = state
        .world
        .traffic(
            tol_model::AxialCoord::new(query.q.unwrap_or(0), query.r.unwrap_or(0)),
            query.radius.unwrap_or(24),
        )
        .await?;
    Ok(Json(tol_protocol::harvest::TrafficResponse {
        tiles: rows
            .into_iter()
            .map(|(q, r, wear)| tol_protocol::harvest::TrafficTileDto { q, r, wear })
            .collect(),
    }))
}
