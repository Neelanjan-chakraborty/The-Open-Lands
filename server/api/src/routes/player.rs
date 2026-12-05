use axum::{Json, extract::State};
use tol_protocol::PlayerProfile;

use crate::{
    auth::AuthUser, error::AppError, routes::auth::load_profile, state::AppState,
};

pub async fn profile(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<PlayerProfile>, AppError> {
    let profile = load_profile(&state.pool, user.player_id).await?;
    Ok(Json(profile))
}
