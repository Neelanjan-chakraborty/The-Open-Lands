use std::future::Future;

use axum::{
    extract::FromRequestParts,
    http::{header::AUTHORIZATION, request::Parts},
};
use tol_model::{PlayerId, UserId};

use crate::{auth::jwt, error::AppError, state::AppState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthUser {
    pub user_id: UserId,
    pub player_id: PlayerId,
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
        async move {
            let header = parts
                .headers
                .get(AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                .ok_or(AppError::Unauthorized)?;

            let token = header
                .strip_prefix("Bearer ")
                .or_else(|| header.strip_prefix("bearer "))
                .ok_or(AppError::Unauthorized)?;

            let claims = jwt::decode_claims(&state.config.jwt_secret, token)?;

            Ok(Self {
                user_id: UserId::from_uuid(claims.sub),
                player_id: PlayerId::from_uuid(claims.pid),
            })
        }
    }
}
