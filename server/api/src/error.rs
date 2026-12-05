use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;
use thiserror::Error;
use tol_protocol::{ApiError, ApiErrorBody, FieldError};

#[derive(Debug, Error)]
pub enum AppError {
    #[error("request validation failed")]
    Validation(Vec<FieldError>),
    #[error("authentication is required")]
    Unauthorized,
    #[error("invalid username or password")]
    InvalidCredentials,
    #[error("you do not have permission to do that")]
    Forbidden,
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error(transparent)]
    World(#[from] tol_world::WorldError),
    #[error(transparent)]
    Territory(#[from] tol_world::TerritoryError),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

impl AppError {
    #[must_use]
    pub fn internal(error: impl Into<anyhow::Error>) -> Self {
        Self::Internal(error.into())
    }

    fn status_and_code(&self) -> (StatusCode, &'static str) {
        match self {
            Self::Validation(_) => (StatusCode::UNPROCESSABLE_ENTITY, "VALIDATION_FAILED"),
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, "UNAUTHORIZED"),
            Self::InvalidCredentials => (StatusCode::UNAUTHORIZED, "INVALID_CREDENTIALS"),
            Self::Forbidden => (StatusCode::FORBIDDEN, "FORBIDDEN"),
            Self::NotFound(_) => (StatusCode::NOT_FOUND, "NOT_FOUND"),
            Self::Conflict(_) => (StatusCode::CONFLICT, "CONFLICT"),
            Self::World(tol_world::WorldError::ChunkOutOfBounds { .. }) => {
                (StatusCode::BAD_REQUEST, "CHUNK_OUT_OF_BOUNDS")
            }
            Self::World(tol_world::WorldError::TileOutOfBounds { .. }) => {
                (StatusCode::BAD_REQUEST, "TILE_OUT_OF_BOUNDS")
            }
            Self::Territory(error) => match error {
                tol_world::TerritoryError::AlreadySettled => {
                    (StatusCode::CONFLICT, "SETTLEMENT_EXISTS")
                }
                tol_world::TerritoryError::SettlementNotFound => {
                    (StatusCode::NOT_FOUND, "SETTLEMENT_NOT_FOUND")
                }
                tol_world::TerritoryError::InvalidLocation => {
                    (StatusCode::UNPROCESSABLE_ENTITY, "INVALID_LOCATION")
                }
                tol_world::TerritoryError::Water => {
                    (StatusCode::UNPROCESSABLE_ENTITY, "WATER_TILE")
                }
                tol_world::TerritoryError::Occupied => (StatusCode::CONFLICT, "TILE_OCCUPIED"),
                tol_world::TerritoryError::TooClose => {
                    (StatusCode::CONFLICT, "SETTLEMENT_TOO_CLOSE")
                }
                tol_world::TerritoryError::TerritoryOverlap => {
                    (StatusCode::CONFLICT, "TERRITORY_OVERLAP")
                }
                tol_world::TerritoryError::Protected => {
                    (StatusCode::CONFLICT, "TERRITORY_PROTECTED")
                }
                tol_world::TerritoryError::AlreadyOwned => {
                    (StatusCode::CONFLICT, "TERRITORY_ALREADY_OWNED")
                }
                tol_world::TerritoryError::NoSupplyConnection => {
                    (StatusCode::UNPROCESSABLE_ENTITY, "NO_SUPPLY_CONNECTION")
                }
                tol_world::TerritoryError::TooFarFromSupply => {
                    (StatusCode::UNPROCESSABLE_ENTITY, "TOO_FAR_FROM_SUPPLY")
                }
                tol_world::TerritoryError::InsufficientGold => {
                    (StatusCode::CONFLICT, "INSUFFICIENT_GOLD")
                }
                tol_world::TerritoryError::World(tol_world::WorldError::ChunkOutOfBounds {
                    ..
                }) => (StatusCode::BAD_REQUEST, "CHUNK_OUT_OF_BOUNDS"),
                tol_world::TerritoryError::World(tol_world::WorldError::TileOutOfBounds {
                    ..
                }) => (StatusCode::BAD_REQUEST, "TILE_OUT_OF_BOUNDS"),
                tol_world::TerritoryError::Database(_) | tol_world::TerritoryError::World(_) => {
                    (StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR")
                }
            },
            Self::World(_) | Self::Internal(_) => {
                (StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR")
            }
        }
    }

    fn message(&self) -> String {
        match self {
            Self::Validation(_) => "one or more fields are invalid".to_string(),
            Self::Unauthorized => "authentication is required".to_string(),
            Self::InvalidCredentials => "invalid username or password".to_string(),
            Self::Forbidden => "you do not have permission to do that".to_string(),
            Self::NotFound(message) | Self::Conflict(message) => message.clone(),
            Self::World(error) => error.to_string(),
            Self::Territory(error) => match error {
                tol_world::TerritoryError::Database(_) | tol_world::TerritoryError::World(_) => {
                    "an internal error occurred".to_string()
                }
                other => other.to_string(),
            },
            Self::Internal(_) => "an internal error occurred".to_string(),
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, code) = self.status_and_code();

        if let Self::Internal(error) = &self {
            tracing::error!(error = ?error, "request failed with an internal error");
        }
        if let Self::World(error @ tol_world::WorldError::Database(_)) = &self {
            tracing::error!(error = ?error, "world service database failure");
        }
        if let Self::Territory(error @ tol_world::TerritoryError::Database(_)) = &self {
            tracing::error!(error = ?error, "territory database failure");
        }

        let details = match &self {
            Self::Validation(errors) => Some(json!({ "fields": errors })),
            _ => None,
        };

        let body = ApiErrorBody {
            error: ApiError {
                code: code.to_string(),
                message: self.message(),
                request_id: None,
                details,
            },
        };

        (status, Json(body)).into_response()
    }
}

impl From<sqlx::Error> for AppError {
    fn from(error: sqlx::Error) -> Self {
        Self::Internal(error.into())
    }
}

pub fn is_unique_violation(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .and_then(|database_error| database_error.code())
        .is_some_and(|code| code == "23505")
}
