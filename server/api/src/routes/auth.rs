use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgPool};
use tol_model::{PlayerId, ResourceKind, UserId, WorldId};
use tol_protocol::{AuthResponse, LoginRequest, PlayerProfile, RefreshRequest, RegisterRequest};
use uuid::Uuid;

use crate::{
    auth::{jwt, password, refresh},
    error::{AppError, is_unique_violation},
    state::AppState,
};

pub async fn register(
    State(state): State<AppState>,
    Json(request): Json<RegisterRequest>,
) -> Result<Json<AuthResponse>, AppError> {
    request.validate().map_err(AppError::Validation)?;

    let username = request.normalized_username();
    let username_lower = username.to_lowercase();
    let civilization = request.normalized_civilization();

    let password = request.password;
    let password_hash = tokio::task::spawn_blocking(move || password::hash_password(&password))
        .await
        .map_err(AppError::internal)??;

    let user_id = Uuid::now_v7();
    let player_id = Uuid::now_v7();
    let world_id = state.world.record().id;

    let mut transaction = state.pool.begin().await.map_err(AppError::internal)?;

    if let Err(error) = sqlx::query(
        r#"
        INSERT INTO users (id, username, username_lower, password_hash)
        VALUES ($1, $2, $3, $4)
        "#,
    )
    .bind(user_id)
    .bind(&username)
    .bind(&username_lower)
    .bind(&password_hash)
    .execute(&mut *transaction)
    .await
    {
        if is_unique_violation(&error) {
            return Err(AppError::Conflict(
                "that username is already taken".to_string(),
            ));
        }
        return Err(AppError::internal(error));
    }

    sqlx::query(
        r#"
        INSERT INTO players (id, user_id, world_id, display_name, civilization)
        VALUES ($1, $2, $3, $4, $5)
        "#,
    )
    .bind(player_id)
    .bind(user_id)
    .bind(world_id)
    .bind(&username)
    .bind(&civilization)
    .execute(&mut *transaction)
    .await
    .map_err(AppError::internal)?;

    for kind in ResourceKind::ALL {
        let stock = state.config.economy.starting_resources.get(kind);
        sqlx::query(
            r#"
            INSERT INTO player_resources
                (player_id, world_id, resource, amount, capacity, production_per_hour)
            VALUES ($1, $2, $3, $4, $5, $6)
            "#,
        )
        .bind(player_id)
        .bind(world_id)
        .bind(kind.code())
        .bind(stock.amount)
        .bind(stock.capacity)
        .bind(stock.production_per_hour)
        .execute(&mut *transaction)
        .await
        .map_err(AppError::internal)?;
    }

    sqlx::query(
        r#"
        INSERT INTO game_events (world_id, player_id, event_type, payload)
        VALUES ($1, $2, 'player.registered', $3)
        "#,
    )
    .bind(world_id)
    .bind(player_id)
    .bind(serde_json::json!({
        "username": username,
        "civilization": civilization,
    }))
    .execute(&mut *transaction)
    .await
    .map_err(AppError::internal)?;

    transaction.commit().await.map_err(AppError::internal)?;

    let player = load_profile(&state.pool, PlayerId::from_uuid(player_id)).await?;
    Ok(Json(session(&state, user_id, player_id, player).await?))
}

pub async fn login(
    State(state): State<AppState>,
    Json(request): Json<LoginRequest>,
) -> Result<Json<AuthResponse>, AppError> {
    request.validate().map_err(AppError::Validation)?;

    let username_lower = request.username.trim().to_lowercase();

    let user = sqlx::query_as::<_, UserAuthRow>(
        "SELECT id, password_hash FROM users WHERE username_lower = $1",
    )
    .bind(&username_lower)
    .fetch_optional(&state.pool)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::InvalidCredentials)?;

    let password = request.password;
    let password_hash = user.password_hash;
    let valid =
        tokio::task::spawn_blocking(move || password::verify_password(&password, &password_hash))
            .await
            .map_err(AppError::internal)?;

    if !valid {
        return Err(AppError::InvalidCredentials);
    }

    let player_id: (Uuid,) = sqlx::query_as(
        r#"
        UPDATE players
        SET last_active_at = now()
        WHERE user_id = $1
        RETURNING id
        "#,
    )
    .bind(user.id)
    .fetch_one(&state.pool)
    .await
    .map_err(AppError::internal)?;

    let player = load_profile(&state.pool, PlayerId::from_uuid(player_id.0)).await?;
    Ok(Json(session(&state, user.id, player_id.0, player).await?))
}

pub(crate) async fn load_profile(
    pool: &PgPool,
    player_id: PlayerId,
) -> Result<PlayerProfile, AppError> {
    let row = sqlx::query_as::<_, ProfileRow>(
        r#"
        SELECT p.id AS player_id, p.user_id, p.world_id, u.username,
               p.display_name, p.civilization, p.created_at, p.last_active_at
        FROM players p
        JOIN users u ON u.id = p.user_id
        WHERE p.id = $1
        "#,
    )
    .bind(player_id.as_uuid())
    .fetch_optional(pool)
    .await
    .map_err(AppError::internal)?
    .ok_or_else(|| AppError::NotFound("player not found".to_string()))?;

    Ok(row.into_profile())
}

#[derive(Debug, FromRow)]
struct UserAuthRow {
    id: Uuid,
    password_hash: String,
}

#[derive(Debug, FromRow)]
struct ProfileRow {
    player_id: Uuid,
    user_id: Uuid,
    world_id: Uuid,
    username: String,
    display_name: String,
    civilization: String,
    created_at: DateTime<Utc>,
    last_active_at: DateTime<Utc>,
}

impl ProfileRow {
    fn into_profile(self) -> PlayerProfile {
        PlayerProfile {
            player_id: PlayerId::from_uuid(self.player_id),
            user_id: UserId::from_uuid(self.user_id),
            world_id: WorldId::from_uuid(self.world_id),
            username: self.username,
            display_name: self.display_name,
            civilization: self.civilization,
            created_at: self.created_at,
            last_active_at: self.last_active_at,
        }
    }
}

/// A fresh access token plus a new refresh-token family.
pub(crate) async fn session(
    state: &AppState,
    user_id: Uuid,
    player_id: Uuid,
    player: PlayerProfile,
) -> Result<AuthResponse, AppError> {
    let (token, expires_at) = jwt::issue(
        &state.config.jwt_secret,
        user_id,
        player_id,
        state.config.jwt_ttl,
    )
    .map_err(AppError::internal)?;
    let refresh = refresh::issue(&state.pool, user_id, player_id, state.config.refresh_ttl).await?;
    Ok(AuthResponse {
        token,
        expires_at,
        player,
        refresh_token: Some(refresh.token),
        refresh_expires_at: Some(refresh.expires_at),
    })
}

/// Exchange a refresh token for a new access token and a new refresh token.
pub async fn refresh_session(
    State(state): State<AppState>,
    Json(request): Json<RefreshRequest>,
) -> Result<Json<AuthResponse>, AppError> {
    let rotated = refresh::rotate(
        &state.pool,
        &request.refresh_token,
        state.config.refresh_ttl,
    )
    .await?;
    let player = load_profile(&state.pool, PlayerId::from_uuid(rotated.player_id)).await?;
    let (token, expires_at) = jwt::issue(
        &state.config.jwt_secret,
        rotated.user_id,
        rotated.player_id,
        state.config.jwt_ttl,
    )
    .map_err(AppError::internal)?;
    Ok(Json(AuthResponse {
        token,
        expires_at,
        player,
        refresh_token: Some(rotated.issued.token),
        refresh_expires_at: Some(rotated.issued.expires_at),
    }))
}

/// Revoke a refresh token's family. Idempotent; an unknown token is not an error.
pub async fn logout(
    State(state): State<AppState>,
    Json(request): Json<RefreshRequest>,
) -> Result<StatusCode, AppError> {
    refresh::revoke(&state.pool, &request.refresh_token).await?;
    Ok(StatusCode::NO_CONTENT)
}
