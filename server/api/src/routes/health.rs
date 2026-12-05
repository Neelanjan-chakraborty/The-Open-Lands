use axum::{extract::State, http::StatusCode};

use crate::{error::AppError, state::AppState};

pub async fn health() -> StatusCode {
    StatusCode::OK
}

pub async fn ready(State(state): State<AppState>) -> Result<StatusCode, AppError> {
    sqlx::query("SELECT 1")
        .execute(&state.pool)
        .await
        .map_err(AppError::internal)?;
    Ok(StatusCode::OK)
}
