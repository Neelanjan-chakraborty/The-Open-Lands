use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::Deserialize;
use tol_model::AxialCoord;
use tol_protocol::{
    AbandonRequest, AppointGovernorRequest, ChronicleEntryDto, ChronicleResponse, CoordDto,
    CreateKingdomRequest, DeclareWarRequest, HomelandDto, InviteRequest, KingdomDto, MemberDto,
    OverlordDto, OwnerCountDto, ProposeTreatyRequest, ProvinceDto, ProvincesResponse, SiegeDto,
    SiegesResponse, StartSiegeRequest, TreatiesResponse, TreatyDto, WarDto, WarsResponse,
};
use tol_world::{KingdomView, ProvinceView, SiegeRow, TreatyRow, WarRow};
use uuid::Uuid;

use crate::{auth::AuthUser, error::AppError, state::AppState};

fn coord(value: AxialCoord) -> CoordDto {
    CoordDto {
        q: value.q,
        r: value.r,
    }
}

fn siege_dto(row: SiegeRow) -> SiegeDto {
    SiegeDto {
        id: row.id,
        province: coord(row.center()),
        kind: row.kind(),
        status: row.state(),
        attacker_player_id: row.attacker_player_id,
        defender_player_id: row.defender_player_id,
        war_id: row.war_id,
        pressure: row.pressure,
        started_at: row.started_at,
        occupation_ends_at: row.occupation_ends_at,
        finished_at: row.finished_at,
    }
}

fn province_dto(view: ProvinceView) -> ProvinceDto {
    ProvinceDto {
        center: coord(view.center),
        status: view.status,
        controller_player_id: view.controller,
        kingdom_id: view.kingdom,
        governor_player_id: view.governor,
        previous_controller_player_id: view.previous_controller,
        restitution_player_id: view.restitution_player,
        restitution_until: view.restitution_until,
        strategic_value: view.strategic_value,
        owners: view
            .owners
            .into_iter()
            .map(|(player_id, tiles)| OwnerCountDto { player_id, tiles })
            .collect(),
        siege: view.siege.map(siege_dto),
    }
}

fn kingdom_dto(view: KingdomView) -> KingdomDto {
    KingdomDto {
        id: view.id,
        name: view.name,
        ruler_player_id: view.ruler,
        status: view.status,
        founded_at: view.founded_at,
        war_exhaustion: view.war_exhaustion,
        members: view
            .members
            .into_iter()
            .map(|member| MemberDto {
                player_id: member.player_id,
                role: member.role,
                joined_at: member.joined_at,
            })
            .collect(),
        overlord: view
            .overlord
            .map(|(kingdom_id, tribute_percent)| OverlordDto {
                kingdom_id,
                tribute_percent,
            }),
        vassals: view.vassals,
    }
}

fn war_dto(row: WarRow) -> WarDto {
    WarDto {
        id: row.id,
        declarer_player_id: row.declarer_player_id,
        target_player_id: row.target_player_id,
        declarer_kingdom_id: row.declarer_kingdom_id,
        target_kingdom_id: row.target_kingdom_id,
        declared_at: row.declared_at,
        ends_at: row.ends_at,
        extended: row.extended,
        truce_until: row.truce_until,
        ended_early_at: row.ended_early_at,
    }
}

fn treaty_dto(row: TreatyRow) -> TreatyDto {
    TreatyDto {
        id: row.id,
        war_id: row.war_id,
        kind: row.kind,
        proposer_player_id: row.proposer_player_id,
        target_player_id: row.target_player_id,
        terms: row.terms,
        status: row.status,
        proposed_at: row.proposed_at,
        expires_at: row.expires_at,
        resolved_at: row.resolved_at,
    }
}

// ----------------------------------------------------------- provinces

#[derive(Debug, Deserialize)]
pub struct NearQuery {
    q: Option<i32>,
    r: Option<i32>,
    radius: Option<i32>,
}

pub async fn provinces(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(query): Query<NearQuery>,
) -> Result<Json<ProvincesResponse>, AppError> {
    let around = AxialCoord::new(query.q.unwrap_or(0), query.r.unwrap_or(0));
    let views = state
        .world
        .provinces_near(around, query.radius.unwrap_or(2))
        .await?;
    Ok(Json(ProvincesResponse {
        provinces: views.into_iter().map(province_dto).collect(),
    }))
}

pub async fn province(
    State(state): State<AppState>,
    _user: AuthUser,
    Path((q, r)): Path<(i32, i32)>,
) -> Result<Json<ProvinceDto>, AppError> {
    let view = state.world.province_view(AxialCoord::new(q, r)).await?;
    Ok(Json(province_dto(view)))
}

pub async fn scout(
    State(state): State<AppState>,
    user: AuthUser,
    Path((q, r)): Path<(i32, i32)>,
) -> Result<StatusCode, AppError> {
    state
        .world
        .scout_province(user.player_id, AxialCoord::new(q, r))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn homeland(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<HomelandDto>, AppError> {
    let view = state.world.homeland(user.player_id).await?;
    Ok(Json(HomelandDto {
        tiles: view.tiles.into_iter().map(coord).collect(),
        shield_until: view.shield_until,
        occupation: view.occupation.map(siege_dto),
    }))
}

pub async fn abandon(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<AbandonRequest>,
) -> Result<StatusCode, AppError> {
    state
        .world
        .abandon_tile(user.player_id, AxialCoord::new(request.q, request.r))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn start_siege(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<StartSiegeRequest>,
) -> Result<(StatusCode, Json<SiegeDto>), AppError> {
    let row = state
        .world
        .start_siege(
            user.player_id,
            AxialCoord::new(request.q, request.r),
            request.kind,
            request.target_player_id,
        )
        .await?;
    Ok((StatusCode::CREATED, Json(siege_dto(row))))
}

pub async fn sieges(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<SiegesResponse>, AppError> {
    let rows = state.world.sieges_of(user.player_id).await?;
    Ok(Json(SiegesResponse {
        sieges: rows.into_iter().map(siege_dto).collect(),
    }))
}

#[derive(Debug, Deserialize)]
pub struct ChronicleQuery {
    player_id: Option<Uuid>,
    q: Option<i32>,
    r: Option<i32>,
    before: Option<i64>,
    limit: Option<i64>,
}

pub async fn chronicle(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(query): Query<ChronicleQuery>,
) -> Result<Json<ChronicleResponse>, AppError> {
    let province = query.q.zip(query.r);
    let rows = state
        .world
        .chronicle_entries(
            query.player_id,
            province,
            query.before,
            query.limit.unwrap_or(30),
        )
        .await
        .map_err(AppError::from)?;
    Ok(Json(ChronicleResponse {
        entries: rows
            .into_iter()
            .map(|row| ChronicleEntryDto {
                id: row.id,
                kind: row.kind,
                q: row.q,
                r: row.r,
                actor_player_id: row.actor_player_id,
                from_player_id: row.from_player_id,
                to_player_id: row.to_player_id,
                narrative: row.narrative,
                occurred_at: row.occurred_at,
            })
            .collect(),
    }))
}

// ------------------------------------------------------------ kingdoms

pub async fn create_kingdom(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<CreateKingdomRequest>,
) -> Result<(StatusCode, Json<KingdomDto>), AppError> {
    request.validate().map_err(AppError::Validation)?;
    let view = state
        .world
        .create_kingdom(user.player_id, &request.name)
        .await?;
    Ok((StatusCode::CREATED, Json(kingdom_dto(view))))
}

pub async fn my_kingdom(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<KingdomDto>, AppError> {
    let view = state
        .world
        .kingdom_of_player(user.player_id)
        .await?
        .ok_or_else(|| AppError::NotFound("you do not belong to a kingdom".to_string()))?;
    Ok(Json(kingdom_dto(view)))
}

pub async fn kingdom(
    State(state): State<AppState>,
    _user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<KingdomDto>, AppError> {
    Ok(Json(kingdom_dto(state.world.kingdom_view(id).await?)))
}

pub async fn invite(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<InviteRequest>,
) -> Result<StatusCode, AppError> {
    state
        .world
        .invite_to_kingdom(user.player_id, request.player_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn accept_invite(
    State(state): State<AppState>,
    user: AuthUser,
    Path(kingdom): Path<Uuid>,
) -> Result<Json<KingdomDto>, AppError> {
    Ok(Json(kingdom_dto(
        state
            .world
            .accept_kingdom_invite(user.player_id, kingdom)
            .await?,
    )))
}

pub async fn leave(State(state): State<AppState>, user: AuthUser) -> Result<StatusCode, AppError> {
    state.world.leave_kingdom(user.player_id, false).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn independence(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<StatusCode, AppError> {
    state.world.leave_kingdom(user.player_id, true).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn appoint_governor(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<AppointGovernorRequest>,
) -> Result<StatusCode, AppError> {
    state
        .world
        .appoint_governor(
            user.player_id,
            request.player_id,
            request.province.map(|p| AxialCoord::new(p.q, p.r)),
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn break_vassalage(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<StatusCode, AppError> {
    state.world.break_vassalage(user.player_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ----------------------------------------------------- wars and treaties

pub async fn declare_war(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<DeclareWarRequest>,
) -> Result<(StatusCode, Json<WarDto>), AppError> {
    let row = state
        .world
        .declare_war(user.player_id, request.target_player_id)
        .await?;
    Ok((StatusCode::CREATED, Json(war_dto(row))))
}

pub async fn wars(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<WarsResponse>, AppError> {
    let rows = state.world.wars_of(user.player_id).await?;
    Ok(Json(WarsResponse {
        wars: rows.into_iter().map(war_dto).collect(),
    }))
}

pub async fn propose_treaty(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<ProposeTreatyRequest>,
) -> Result<(StatusCode, Json<TreatyDto>), AppError> {
    let row = state
        .world
        .propose_treaty(user.player_id, request.war_id, request.terms)
        .await?;
    Ok((StatusCode::CREATED, Json(treaty_dto(row))))
}

pub async fn treaties(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<TreatiesResponse>, AppError> {
    let rows = state.world.treaties_of(user.player_id).await?;
    Ok(Json(TreatiesResponse {
        treaties: rows.into_iter().map(treaty_dto).collect(),
    }))
}

pub async fn accept_treaty(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<TreatyDto>, AppError> {
    Ok(Json(treaty_dto(
        state.world.accept_treaty(user.player_id, id).await?,
    )))
}

pub async fn decline_treaty(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    state.world.decline_treaty(user.player_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
