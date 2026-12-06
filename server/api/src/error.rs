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
    Economy(#[from] tol_world::EconomyError),
    #[error(transparent)]
    Military(#[from] tol_world::MilitaryError),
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
            Self::Economy(error) => economy_status(error),
            Self::Military(error) => military_status(error),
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
            Self::Economy(error) => match error {
                tol_world::EconomyError::Database(_) | tol_world::EconomyError::Corrupt(_) => {
                    "an internal error occurred".to_string()
                }
                other => other.to_string(),
            },
            Self::Military(error) => match error {
                tol_world::MilitaryError::Database(_) | tol_world::MilitaryError::Corrupt(_) => {
                    "an internal error occurred".to_string()
                }
                tol_world::MilitaryError::Economy(
                    tol_world::EconomyError::Database(_) | tol_world::EconomyError::Corrupt(_),
                ) => "an internal error occurred".to_string(),
                other => other.to_string(),
            },
            Self::Internal(_) => "an internal error occurred".to_string(),
        }
    }
}

fn economy_status(error: &tol_world::EconomyError) -> (StatusCode, &'static str) {
    use tol_core::economy::EconomyRejection;
    use tol_world::EconomyError;

    match error {
        EconomyError::SettlementNotFound => (StatusCode::NOT_FOUND, "SETTLEMENT_NOT_FOUND"),
        EconomyError::InvalidLocation => (StatusCode::UNPROCESSABLE_ENTITY, "INVALID_LOCATION"),
        EconomyError::TileNotOwned => (StatusCode::FORBIDDEN, "TILE_NOT_OWNED"),
        EconomyError::Water => (StatusCode::UNPROCESSABLE_ENTITY, "WATER_TILE"),
        EconomyError::TileOccupied => (StatusCode::CONFLICT, "TILE_OCCUPIED"),
        EconomyError::BuildingNotFound => (StatusCode::NOT_FOUND, "BUILDING_NOT_FOUND"),
        EconomyError::RelocationUnavailable => (StatusCode::CONFLICT, "RELOCATION_UNAVAILABLE"),
        EconomyError::BuildingBusy => (StatusCode::CONFLICT, "BUILDING_BUSY"),
        EconomyError::AlreadyQueued => (StatusCode::CONFLICT, "ALREADY_QUEUED"),
        EconomyError::QueueItemNotFound => (StatusCode::NOT_FOUND, "QUEUE_ITEM_NOT_FOUND"),
        EconomyError::QueueItemNotCancellable => {
            (StatusCode::CONFLICT, "QUEUE_ITEM_NOT_CANCELLABLE")
        }
        EconomyError::Rejected(rejection) => match rejection {
            EconomyRejection::InsufficientResources => {
                (StatusCode::CONFLICT, "INSUFFICIENT_RESOURCES")
            }
            EconomyRejection::QueueFull => (StatusCode::CONFLICT, "QUEUE_FULL"),
            EconomyRejection::InsufficientPopulation => {
                (StatusCode::CONFLICT, "INSUFFICIENT_POPULATION")
            }
            EconomyRejection::MaxLevel => (StatusCode::CONFLICT, "MAX_LEVEL"),
            EconomyRejection::RequirementUnmet => {
                (StatusCode::CONFLICT, "UPGRADE_REQUIREMENT_UNMET")
            }
        },
        EconomyError::Database(_) | EconomyError::Corrupt(_) => {
            (StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR")
        }
    }
}

fn military_status(error: &tol_world::MilitaryError) -> (StatusCode, &'static str) {
    use tol_world::MilitaryError;

    match error {
        MilitaryError::Economy(inner) => economy_status(inner),
        MilitaryError::ArmyNotFound => (StatusCode::NOT_FOUND, "ARMY_NOT_FOUND"),
        MilitaryError::BattleNotFound => (StatusCode::NOT_FOUND, "BATTLE_NOT_FOUND"),
        MilitaryError::ArmyNotIdle => (StatusCode::CONFLICT, "ARMY_NOT_IDLE"),
        MilitaryError::ArmyNotReady => (StatusCode::CONFLICT, "ARMY_NOT_READY"),
        MilitaryError::ArmyNotAtSettlement => (StatusCode::CONFLICT, "ARMY_NOT_AT_SETTLEMENT"),
        MilitaryError::SupplyExceeded => (StatusCode::CONFLICT, "SUPPLY_EXCEEDED"),
        MilitaryError::Protected => (StatusCode::CONFLICT, "TERRITORY_PROTECTED"),
        MilitaryError::InvalidTroops => (StatusCode::UNPROCESSABLE_ENTITY, "INVALID_TROOPS"),
        MilitaryError::InvalidDestination => {
            (StatusCode::UNPROCESSABLE_ENTITY, "INVALID_DESTINATION")
        }
        MilitaryError::Impassable => (StatusCode::UNPROCESSABLE_ENTITY, "IMPASSABLE"),
        MilitaryError::Unreachable => (StatusCode::UNPROCESSABLE_ENTITY, "UNREACHABLE"),
        MilitaryError::SameTile => (StatusCode::UNPROCESSABLE_ENTITY, "SAME_TILE"),
        MilitaryError::Database(_) | MilitaryError::Corrupt(_) => {
            (StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR")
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
        if let Self::Economy(
            error @ (tol_world::EconomyError::Database(_) | tol_world::EconomyError::Corrupt(_)),
        ) = &self
        {
            tracing::error!(error = ?error, "economy failure");
        }
        if let Self::Military(
            error @ (tol_world::MilitaryError::Database(_) | tol_world::MilitaryError::Corrupt(_)),
        ) = &self
        {
            tracing::error!(error = ?error, "military failure");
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
