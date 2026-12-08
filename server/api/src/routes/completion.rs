use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::Deserialize;
use tol_model::{AxialCoord, ResourceKind};
use tol_protocol::{
    AdjustTributeRequest, CombatHistoryEntryDto, CombatHistoryResponse, CombatRankingResponse,
    CombatStatsResponse, DefenceGrantRequest, DefenceRequestBody, IntelDto, KingdomCombatResponse,
    PoliciesResponse, PolicyDto, PolicyLogEntryDto, PolicyLogResponse, RankDto, SetPolicyRequest,
    SetVisionRequest, TributeEntryDto, TributeResponse, VisibleArmyDto, VisibleTileDto,
    VisionLevelDto, VisionResponse, WarReportEntryDto, WarReportResponse,
};
use tol_world::{HistoryRow, Period, Scope, VisionLevel};
use uuid::Uuid;

use crate::{auth::AuthUser, error::AppError, state::AppState};

#[derive(Debug, Deserialize)]
pub struct VisionQuery {
    q: Option<i32>,
    r: Option<i32>,
    radius: Option<i32>,
    /// `false` leaves the tile list out (for frequent refreshes of the moving parts).
    tiles: Option<bool>,
}

pub async fn vision(
    State(state): State<AppState>,
    user: AuthUser,
    Query(query): Query<VisionQuery>,
) -> Result<Json<VisionResponse>, AppError> {
    let view = state
        .world
        .vision_with(
            user.player_id,
            AxialCoord::new(query.q.unwrap_or(0), query.r.unwrap_or(0)),
            query.radius.unwrap_or(6),
            query.tiles.unwrap_or(true),
        )
        .await?;
    let players = view
        .players
        .iter()
        .map(|p| tol_protocol::PlayerTagDto {
            player_id: p.player,
            name: p.name.clone(),
            title: p.title.clone(),
            avatar: p.avatar,
            level: p.level,
            kingdom: p.kingdom.clone(),
            relation: p.relation.to_owned(),
            online: state.presence.is_online(p.player),
        })
        .collect();
    Ok(Json(VisionResponse {
        players,
        buildings: view
            .buildings
            .into_iter()
            .map(|b| tol_protocol::VisibleBuildingDto {
                q: b.q,
                r: b.r,
                owner_player_id: b.owner,
                kind: b.kind,
                level: b.level,
                site: b.site,
            })
            .collect(),
        settlements: view
            .settlements
            .into_iter()
            .map(|s| tol_protocol::VisibleSettlementDto {
                q: s.q,
                r: s.r,
                owner_player_id: s.owner,
                name: s.name,
                level: s.level,
            })
            .collect(),
        tiles: view
            .tiles
            .into_iter()
            .map(|tile| VisibleTileDto {
                q: tile.q,
                r: tile.r,
                owner_player_id: tile.owner,
                tile_class: tile.tile_class,
                via: tile.via.to_string(),
            })
            .collect(),
        armies: view
            .armies
            .into_iter()
            .map(|army| VisibleArmyDto {
                id: army.id,
                player_id: army.player_id,
                q: army.q,
                r: army.r,
                status: army.status,
                troops: army.troops,
                via: army.via.to_string(),
            })
            .collect(),
        intel: view
            .intel
            .into_iter()
            .map(|entry| IntelDto {
                province: tol_protocol::CoordDto {
                    q: entry.province.q,
                    r: entry.province.r,
                },
                scouted_at: entry.scouted_at,
                snapshot: entry.snapshot,
                shared_by: entry.shared_by,
            })
            .collect(),
    }))
}

pub async fn set_vision(
    State(state): State<AppState>,
    user: AuthUser,
    Path(alliance): Path<Uuid>,
    Json(request): Json<SetVisionRequest>,
) -> Result<StatusCode, AppError> {
    let level = request.level.map(|level| match level {
        VisionLevelDto::Map => VisionLevel::Map,
        VisionLevelDto::Full => VisionLevel::Full,
    });
    state
        .world
        .set_vision_share(user.player_id, alliance, level)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn set_defence(
    State(state): State<AppState>,
    user: AuthUser,
    Path(alliance): Path<Uuid>,
    Json(request): Json<DefenceGrantRequest>,
) -> Result<StatusCode, AppError> {
    state
        .world
        .set_defence_grant(user.player_id, alliance, request.enabled)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn request_defence(
    State(state): State<AppState>,
    user: AuthUser,
    Path(alliance): Path<Uuid>,
    Json(request): Json<DefenceRequestBody>,
) -> Result<StatusCode, AppError> {
    state
        .world
        .request_defence(
            user.player_id,
            alliance,
            AxialCoord::new(request.q, request.r),
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct PageQuery {
    before: Option<i64>,
    limit: Option<i64>,
}

pub async fn tribute(
    State(state): State<AppState>,
    user: AuthUser,
    Query(query): Query<PageQuery>,
) -> Result<Json<TributeResponse>, AppError> {
    let rows = state
        .world
        .tribute_history(user.player_id, query.before, query.limit.unwrap_or(30))
        .await?;
    Ok(Json(TributeResponse {
        entries: rows
            .into_iter()
            .map(|row| TributeEntryDto {
                id: row.id,
                vassal_kingdom_id: row.vassal_kingdom_id,
                overlord_kingdom_id: row.overlord_kingdom_id,
                from_player_id: row.from_player_id,
                resource: ResourceKind::from_code(row.resource)
                    .map_or("unknown", ResourceKind::name)
                    .to_string(),
                basis: row.basis,
                percent: row.percent,
                amount: row.amount,
                status: row.status,
                created_at: row.created_at,
                delivered_at: row.delivered_at,
            })
            .collect(),
    }))
}

pub async fn adjust_tribute(
    State(state): State<AppState>,
    user: AuthUser,
    Path(vassal): Path<Uuid>,
    Json(request): Json<AdjustTributeRequest>,
) -> Result<StatusCode, AppError> {
    state
        .world
        .adjust_tribute(user.player_id, vassal, request.percent, request.suspended)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn release_vassal(
    State(state): State<AppState>,
    user: AuthUser,
    Path(vassal): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    state.world.release_vassal(user.player_id, vassal).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn policies(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<PoliciesResponse>, AppError> {
    let views = state.world.policies_of(user.player_id).await?;
    Ok(Json(PoliciesResponse {
        policies: views
            .into_iter()
            .map(|view| PolicyDto {
                key: view.key,
                active: view.active,
                pending: view.pending,
                effective_at: view.effective_at,
            })
            .collect(),
    }))
}

pub async fn set_policy(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<SetPolicyRequest>,
) -> Result<Json<PolicyDto>, AppError> {
    let view = state
        .world
        .set_policy(user.player_id, &request.key, request.value)
        .await?;
    Ok(Json(PolicyDto {
        key: view.key,
        active: view.active,
        pending: view.pending,
        effective_at: view.effective_at,
    }))
}

pub async fn policy_log(
    State(state): State<AppState>,
    user: AuthUser,
    Query(query): Query<PageQuery>,
) -> Result<Json<PolicyLogResponse>, AppError> {
    let rows = state
        .world
        .policy_log(user.player_id, query.before, query.limit.unwrap_or(30))
        .await?;
    Ok(Json(PolicyLogResponse {
        entries: rows
            .into_iter()
            .map(|row| PolicyLogEntryDto {
                id: row.id,
                key: row.key,
                old_value: row.old_value,
                new_value: row.new_value,
                changed_by: row.changed_by,
                changed_at: row.changed_at,
                effective_at: row.effective_at,
            })
            .collect(),
    }))
}

#[derive(Debug, Deserialize)]
pub struct RankingQuery {
    scope: Option<String>,
    period: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

pub async fn combat_ranking(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(query): Query<RankingQuery>,
) -> Result<Json<CombatRankingResponse>, AppError> {
    let scope_name = query.scope.unwrap_or_else(|| "player".to_string());
    let period_name = query.period.unwrap_or_else(|| "week".to_string());
    let scope = match scope_name.as_str() {
        "player" => Scope::Player,
        "kingdom" => Scope::Kingdom,
        _ => return Err(AppError::NotFound("unknown scope".to_string())),
    };
    let period = match period_name.as_str() {
        "day" => Period::Day,
        "week" => Period::Week,
        "month" => Period::Month,
        "season" => Period::Season,
        "all" => Period::All,
        _ => return Err(AppError::NotFound("unknown period".to_string())),
    };
    let rows = state
        .world
        .combat_ranking(
            scope,
            period,
            query.limit.unwrap_or(20),
            query.offset.unwrap_or(0),
        )
        .await?;
    Ok(Json(CombatRankingResponse {
        scope: scope_name,
        period: period_name,
        entries: rows
            .into_iter()
            .map(|row| RankDto {
                rank: row.rank,
                id: row.id,
                name: row.name,
                wins: row.wins,
                losses: row.losses,
                score: row.score,
                units_deployed: row.units_deployed,
                units_lost: row.units_lost,
            })
            .collect(),
    }))
}

fn history(rows: Vec<HistoryRow>) -> CombatHistoryResponse {
    CombatHistoryResponse {
        entries: rows
            .into_iter()
            .map(|row| CombatHistoryEntryDto {
                seq: row.seq,
                battle_id: row.battle_id,
                occurred_at: row.occurred_at,
                role: row.role,
                won: row.won,
                opponent_player_id: row.opponent_player_id,
                war_id: row.war_id,
                siege_id: row.siege_id,
                homeland: row.homeland,
                troops_in: row.troops_in,
                troops_lost: row.troops_lost,
                plunder: row.plunder,
            })
            .collect(),
    }
}

pub async fn my_history(
    State(state): State<AppState>,
    user: AuthUser,
    Query(query): Query<PageQuery>,
) -> Result<Json<CombatHistoryResponse>, AppError> {
    let rows = state
        .world
        .player_combat_history(user.player_id, query.before, query.limit.unwrap_or(30))
        .await?;
    Ok(Json(history(rows)))
}

pub async fn kingdom_history(
    State(state): State<AppState>,
    user: AuthUser,
    Path(kingdom): Path<Uuid>,
    Query(query): Query<PageQuery>,
) -> Result<Json<KingdomCombatResponse>, AppError> {
    let summary = state.world.kingdom_combat_summary(kingdom).await?;
    let detailed = state
        .world
        .can_view_kingdom_record(user.player_id, kingdom)
        .await?;
    let entries = if detailed {
        history(
            state
                .world
                .kingdom_combat_history(kingdom, query.before, query.limit.unwrap_or(30))
                .await?,
        )
        .entries
    } else {
        Vec::new()
    };
    Ok(Json(KingdomCombatResponse {
        summary: stats(summary),
        detailed,
        entries,
    }))
}

fn stats(stats: tol_world::LifetimeStats) -> CombatStatsResponse {
    CombatStatsResponse {
        battles: stats.battles,
        wins: stats.wins,
        losses: stats.losses,
        units_deployed: stats.units_deployed,
        units_lost: stats.units_lost,
        homeland_battles: stats.homeland_battles,
        siege_battles: stats.siege_battles,
    }
}

pub async fn my_stats(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<CombatStatsResponse>, AppError> {
    Ok(Json(stats(
        state.world.lifetime_stats(user.player_id).await?,
    )))
}

pub async fn war_report(
    State(state): State<AppState>,
    _user: AuthUser,
    Path(war): Path<Uuid>,
) -> Result<Json<WarReportResponse>, AppError> {
    let rows = state.world.war_report(war).await?;
    Ok(Json(WarReportResponse {
        war_id: war,
        participants: rows
            .into_iter()
            .map(|row| WarReportEntryDto {
                player_id: row.player_id,
                kingdom_id: row.kingdom_id,
                battles: row.battles,
                wins: row.wins,
                units_deployed: row.units_deployed,
                units_lost: row.units_lost,
            })
            .collect(),
    }))
}

/// Let the signed-in player link a SpacetimeDB identity to themselves. 404
/// unless the mirror is enabled.
pub async fn mirror_link(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<tol_protocol::MirrorLinkResponse>, AppError> {
    let Some(mirror) = state.config.mirror.as_ref() else {
        return Err(AppError::NotFound(
            "the live-state mirror is not enabled".to_string(),
        ));
    };
    let expires_unix =
        chrono::Utc::now().timestamp() + i64::try_from(mirror.ttl.as_secs()).unwrap_or(300);
    let player = user.player_id.as_uuid();
    Ok(Json(tol_protocol::MirrorLinkResponse {
        url: mirror.public_url.clone(),
        database: mirror.database.clone(),
        player_id: player,
        expires_unix,
        mac: crate::mirror::link_mac(&mirror.secret, &player.to_string(), expires_unix),
    }))
}
