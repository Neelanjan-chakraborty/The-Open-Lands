use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::Deserialize;
use tol_config::ResourceCost;
use tol_protocol::{
    AllianceDto, AllianceProposalDto, AlliancesResponse, ChatChannelDto, ChatMessageDto,
    DissolveResponse, LeaderboardEntryDto, LeaderboardResponse, MessagesResponse,
    PostMessageRequest, ProposeAllianceRequest, ReportRequest, ResourceAmountsDto,
};
use tol_world::{AllianceProposalRow, AllianceRow, Board, ChatRow, ChatTarget, LeaderboardEntry};
use uuid::Uuid;

use crate::{auth::AuthUser, error::AppError, state::AppState};

fn target(channel: &ChatChannelDto) -> ChatTarget {
    match channel {
        ChatChannelDto::Global => ChatTarget::Global,
        ChatChannelDto::Kingdom => ChatTarget::Kingdom,
        ChatChannelDto::Direct { player_id } => ChatTarget::Direct(player_id.as_uuid()),
    }
}

fn message(row: ChatRow) -> ChatMessageDto {
    ChatMessageDto {
        id: row.id,
        channel: row.channel,
        kind: row.kind,
        sender_player_id: row.sender_player_id,
        recipient_player_id: row.recipient_player_id,
        body: row.body,
        ref_id: row.ref_id,
        created_at: row.created_at,
        sender_name: row.sender_name,
    }
}

fn amounts(value: &serde_json::Value) -> ResourceAmountsDto {
    let cost: ResourceCost = serde_json::from_value(value.clone()).unwrap_or_default();
    ResourceAmountsDto {
        food: cost.food,
        wood: cost.wood,
        stone: cost.stone,
        gold: cost.gold,
    }
}

fn proposal(row: AllianceProposalRow) -> AllianceProposalDto {
    AllianceProposalDto {
        id: row.id,
        proposer_player_id: row.proposer_player_id,
        target_player_id: row.target_player_id,
        tribute: amounts(&row.tribute),
        term_hours: row.term_hours,
        status: row.status,
        created_at: row.created_at,
        expires_at: row.expires_at,
    }
}

fn alliance(row: AllianceRow) -> AllianceDto {
    AllianceDto {
        id: row.id,
        a_player_id: row.a_player_id,
        b_player_id: row.b_player_id,
        a_kingdom_id: row.a_kingdom_id,
        b_kingdom_id: row.b_kingdom_id,
        tribute: amounts(&row.tribute),
        formed_at: row.formed_at,
        ends_at: row.ends_at,
        status: row.status,
        dissolve_requested_by: row.dissolve_requested_by,
    }
}

pub async fn post_message(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<PostMessageRequest>,
) -> Result<(StatusCode, Json<ChatMessageDto>), AppError> {
    let row = state
        .world
        .post_message(user.player_id, target(&request.channel), &request.body)
        .await?;
    Ok((StatusCode::CREATED, Json(message(row))))
}

#[derive(Debug, Deserialize)]
pub struct MessagesQuery {
    channel: Option<String>,
    player_id: Option<Uuid>,
    after: Option<i64>,
    limit: Option<i64>,
}

pub async fn messages(
    State(state): State<AppState>,
    user: AuthUser,
    Query(query): Query<MessagesQuery>,
) -> Result<Json<MessagesResponse>, AppError> {
    let channel = match (
        query.channel.as_deref().unwrap_or("global"),
        query.player_id,
    ) {
        ("global", _) => ChatTarget::Global,
        ("kingdom", _) => ChatTarget::Kingdom,
        ("direct", Some(other)) => ChatTarget::Direct(other),
        _ => {
            return Err(AppError::Validation(vec![tol_protocol::FieldError::new(
                "channel",
                "use global, kingdom, or direct with player_id",
            )]));
        }
    };
    let rows = state
        .world
        .messages(
            user.player_id,
            channel,
            query.after,
            query.limit.unwrap_or(50),
        )
        .await?;
    Ok(Json(MessagesResponse {
        messages: rows.into_iter().map(message).collect(),
    }))
}

pub async fn report(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<i64>,
    Json(request): Json<ReportRequest>,
) -> Result<StatusCode, AppError> {
    state
        .world
        .report_message(user.player_id, id, request.reason.as_deref().unwrap_or(""))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn propose_alliance(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<ProposeAllianceRequest>,
) -> Result<(StatusCode, Json<AllianceProposalDto>), AppError> {
    let tribute = ResourceCost {
        food: request.tribute.food,
        wood: request.tribute.wood,
        stone: request.tribute.stone,
        gold: request.tribute.gold,
    };
    let row = state
        .world
        .propose_alliance(
            user.player_id,
            request.target_player_id,
            tribute,
            request.term_hours,
        )
        .await?;
    Ok((StatusCode::CREATED, Json(proposal(row))))
}

pub async fn alliances(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<AlliancesResponse>, AppError> {
    let alliances = state.world.alliances_of(user.player_id).await?;
    let proposals = state.world.proposals_of(user.player_id).await?;
    Ok(Json(AlliancesResponse {
        alliances: alliances.into_iter().map(alliance).collect(),
        proposals: proposals.into_iter().map(proposal).collect(),
    }))
}

pub async fn accept_alliance(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<AllianceDto>, AppError> {
    Ok(Json(alliance(
        state.world.accept_alliance(user.player_id, id).await?,
    )))
}

pub async fn answer_proposal(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    state.world.answer_proposal(user.player_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn dissolve(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<DissolveResponse>, AppError> {
    let dissolved = state.world.dissolve_alliance(user.player_id, id).await?;
    Ok(Json(DissolveResponse { dissolved }))
}

pub async fn break_alliance(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    state.world.break_alliance(user.player_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct BoardQuery {
    limit: Option<i64>,
}

fn entry(row: LeaderboardEntry) -> LeaderboardEntryDto {
    LeaderboardEntryDto {
        rank: row.rank,
        player_id: row.player_id,
        name: row.name,
        score: row.score,
    }
}

pub async fn leaderboard(
    State(state): State<AppState>,
    user: AuthUser,
    Path(board): Path<String>,
    Query(query): Query<BoardQuery>,
) -> Result<Json<LeaderboardResponse>, AppError> {
    let kind = match board.as_str() {
        "territory" => Board::Territory,
        "economy" => Board::Economy,
        "combat" => Board::Combat,
        _ => return Err(AppError::NotFound("unknown leaderboard".to_string())),
    };
    let (top, mine) = state
        .world
        .leaderboard(kind, user.player_id, query.limit.unwrap_or(20))
        .await?;
    Ok(Json(LeaderboardResponse {
        board,
        entries: top.into_iter().map(entry).collect(),
        me: mine.map(entry),
    }))
}

pub async fn dm_threads(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<tol_protocol::social::DmThreadsResponse>, AppError> {
    let rows = state.world.dm_threads(user.player_id).await?;
    Ok(Json(tol_protocol::social::DmThreadsResponse {
        threads: rows
            .into_iter()
            .map(|t| tol_protocol::social::DmThreadDto {
                player_id: t.other,
                name: t.other_name,
                avatar: t.avatar,
                status: t.status.as_str().to_owned(),
                started_by_me: t.started_by_me,
                blocked_by_me: t.blocked_by_me,
                last_body: t.last_body,
                last_at: t.last_at,
                unread: t.unread,
            })
            .collect(),
    }))
}

pub async fn dm_accept(
    State(state): State<AppState>,
    user: AuthUser,
    axum::extract::Path(player): axum::extract::Path<Uuid>,
) -> Result<StatusCode, AppError> {
    state.world.accept_dm(user.player_id, player).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn dm_block(
    State(state): State<AppState>,
    user: AuthUser,
    axum::extract::Path(player): axum::extract::Path<Uuid>,
) -> Result<StatusCode, AppError> {
    state.world.block_dm(user.player_id, player).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn dm_unblock(
    State(state): State<AppState>,
    user: AuthUser,
    axum::extract::Path(player): axum::extract::Path<Uuid>,
) -> Result<StatusCode, AppError> {
    state.world.unblock_dm(user.player_id, player).await?;
    Ok(StatusCode::NO_CONTENT)
}
