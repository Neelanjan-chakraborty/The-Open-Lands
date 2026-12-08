//! Names, profiles, the walkthrough, achievements, account deletion and Google sign-in.

use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::Deserialize;
use tol_config::ResourceCost;
use tol_model::PlayerId;
use tol_protocol::{
    AuthResponse,
    economy::ResourceAmountsDto,
    profile::{
        AchievementDto, AchievementsResponse, AuthConfigResponse, ClaimResponse, GoogleCodeRequest,
        GoogleLoginResponse, NameCheckResponse, ProfileResponse, ProfileStats, PublicProfile,
        SetNameRequest, TierDto, TutorialRequest, UpdateProfileRequest,
    },
};
use uuid::Uuid;

use crate::{
    auth::{AuthUser, jwt, password},
    error::{AppError, is_unique_violation},
    routes::auth::load_profile,
    state::AppState,
};

fn amounts(cost: ResourceCost) -> ResourceAmountsDto {
    ResourceAmountsDto {
        food: cost.food,
        wood: cost.wood,
        stone: cost.stone,
        gold: cost.gold,
    }
}

fn stats(s: tol_world::Stats) -> ProfileStats {
    ProfileStats {
        tiles: s.tiles,
        buildings_built: s.buildings_built,
        harvests: s.harvests,
        troops_trained: s.troops_trained,
        battles_won: s.battles_won,
        settlement_level: s.settlement_level,
    }
}

#[derive(Deserialize)]
pub struct NameQuery {
    name: String,
}

pub async fn check_name(
    State(state): State<AppState>,
    user: AuthUser,
    Query(query): Query<NameQuery>,
) -> Result<Json<NameCheckResponse>, AppError> {
    let check = state.world.check_name(user.player_id, &query.name).await?;
    Ok(Json(NameCheckResponse {
        valid: check.valid,
        available: check.available,
        reason: check.reason,
        suggestions: check.suggestions,
    }))
}

pub async fn set_name(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<SetNameRequest>,
) -> Result<Json<NameCheckResponse>, AppError> {
    let name = state.world.set_name(user.player_id, &request.name).await?;
    let _ = name;
    Ok(Json(NameCheckResponse {
        valid: true,
        available: true,
        reason: None,
        suggestions: Vec::new(),
    }))
}

pub async fn my_profile(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<ProfileResponse>, AppError> {
    let p = state.world.profile(user.player_id).await?;
    Ok(Json(ProfileResponse {
        player_id: p.player_id,
        display_name: p.display_name,
        name_set: p.name_set,
        title: p.title,
        avatar: p.avatar,
        bio: p.bio,
        tutorial_step: p.tutorial_step,
        joined: p.joined,
        stats: stats(p.stats),
        titles: p.titles,
        google_linked: p.google_linked,
        claimable: p.claimable,
    }))
}

pub async fn update_profile(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<UpdateProfileRequest>,
) -> Result<Json<ProfileResponse>, AppError> {
    state
        .world
        .update_profile(
            user.player_id,
            request.avatar,
            request.bio.as_deref(),
            request.title.as_deref(),
        )
        .await?;
    my_profile(State(state), user).await
}

pub async fn public_profile(
    State(state): State<AppState>,
    _user: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<PublicProfile>, AppError> {
    let p = state.world.public_profile(PlayerId::from_uuid(id)).await?;
    Ok(Json(PublicProfile {
        player_id: p.player_id,
        display_name: p.display_name,
        title: p.title,
        avatar: p.avatar,
        bio: p.bio,
        joined: p.joined,
        stats: stats(p.stats),
        featured: p.featured,
    }))
}

pub async fn set_tutorial(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<TutorialRequest>,
) -> Result<Json<ProfileResponse>, AppError> {
    state
        .world
        .set_tutorial_step(user.player_id, request.step)
        .await?;
    my_profile(State(state), user).await
}

pub async fn achievements(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<AchievementsResponse>, AppError> {
    let list = state.world.achievements(user.player_id).await?;
    Ok(Json(AchievementsResponse {
        achievements: list
            .into_iter()
            .map(|a| AchievementDto {
                id: a.def.id,
                name: a.def.name,
                description: a.def.description,
                category: match a.def.category {
                    tol_config::achievements::Category::Milestone => "milestone".to_owned(),
                    tol_config::achievements::Category::Achievement => "achievement".to_owned(),
                },
                progress: a.progress,
                tiers: a
                    .tiers
                    .into_iter()
                    .map(|t| TierDto {
                        threshold: t.threshold,
                        reward: amounts(t.reward),
                        title: t.title,
                        claimed: t.claimed,
                    })
                    .collect(),
            })
            .collect(),
    }))
}

pub async fn claim(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<ClaimResponse>, AppError> {
    let claim = state.world.claim_achievement(user.player_id, &id).await?;
    Ok(Json(ClaimResponse {
        reward: amounts(claim.reward),
        tier: claim.tier,
        title: claim.title,
    }))
}

pub async fn delete_account(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<axum::http::StatusCode, AppError> {
    state
        .world
        .delete_account(user.user_id.as_uuid(), user.player_id)
        .await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

pub async fn auth_config(State(state): State<AppState>) -> Json<AuthConfigResponse> {
    Json(AuthConfigResponse {
        google: state.config.google.enabled(),
        google_client_id: state.config.google.client_id(),
    })
}

/// Link the signed-in account to a Google Play Games account.
pub async fn google_link(
    State(state): State<AppState>,
    user: AuthUser,
    Json(request): Json<GoogleCodeRequest>,
) -> Result<Json<ProfileResponse>, AppError> {
    let subject = state.config.google.subject(&request.code).await?;
    let linked = sqlx::query(
        "INSERT INTO account_links (user_id, provider, subject) VALUES ($1, 'google', $2) \
         ON CONFLICT (user_id, provider) DO UPDATE SET subject = EXCLUDED.subject, linked_at = now()",
    )
    .bind(user.user_id.as_uuid())
    .bind(&subject)
    .execute(&state.pool)
    .await;
    match linked {
        Ok(_) => {}
        Err(error) if is_unique_violation(&error) => {
            return Err(AppError::Conflict(
                "that Google account is already linked to another player".to_owned(),
            ));
        }
        Err(error) => return Err(AppError::internal(error)),
    }
    my_profile(State(state), user).await
}

/// Sign in with a linked Google Play Games account (a new device, or after reinstalling). The account gets a new
/// password, which goes to this device only: that is how a device that has no password renews its session.
pub async fn google_login(
    State(state): State<AppState>,
    Json(request): Json<GoogleCodeRequest>,
) -> Result<Json<GoogleLoginResponse>, AppError> {
    let subject = state.config.google.subject(&request.code).await?;
    let found: Option<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT l.user_id, p.id, u.username FROM account_links l \
         JOIN players p ON p.user_id = l.user_id \
         JOIN users u ON u.id = l.user_id \
         WHERE l.provider = 'google' AND l.subject = $1 AND u.deleted_at IS NULL",
    )
    .bind(&subject)
    .fetch_optional(&state.pool)
    .await
    .map_err(AppError::internal)?;
    let (user_id, player_id, username) = found.ok_or_else(|| {
        AppError::NotFound("no player is linked to that Google account".to_owned())
    })?;
    let new_password = format!("g-{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let hashed = {
        let p = new_password.clone();
        tokio::task::spawn_blocking(move || password::hash_password(&p))
            .await
            .map_err(AppError::internal)??
    };
    sqlx::query("UPDATE users SET password_hash = $2 WHERE id = $1")
        .bind(user_id)
        .bind(hashed)
        .execute(&state.pool)
        .await
        .map_err(AppError::internal)?;
    sqlx::query("UPDATE players SET last_active_at = now() WHERE id = $1")
        .bind(player_id)
        .execute(&state.pool)
        .await
        .map_err(AppError::internal)?;
    let player = load_profile(&state.pool, PlayerId::from_uuid(player_id)).await?;
    let (token, expires_at) = jwt::issue(
        &state.config.jwt_secret,
        user_id,
        player_id,
        state.config.jwt_ttl,
    )
    .map_err(AppError::internal)?;
    Ok(Json(GoogleLoginResponse {
        auth: AuthResponse {
            token,
            expires_at,
            player,
        },
        username,
        password: new_password,
    }))
}
