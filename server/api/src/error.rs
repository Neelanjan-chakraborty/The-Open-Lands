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
    Conquest(#[from] tol_world::ConquestError),
    #[error(transparent)]
    Kingdom(#[from] tol_world::KingdomError),
    #[error(transparent)]
    Social(#[from] tol_world::SocialError),
    #[error(transparent)]
    Profile(#[from] tol_world::ProfileError),
    #[error(transparent)]
    Ally(#[from] tol_world::AllyError),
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
                tol_world::TerritoryError::PolicyForbids => {
                    (StatusCode::FORBIDDEN, "POLICY_FORBIDS")
                }
                tol_world::TerritoryError::UnderOccupation => {
                    (StatusCode::CONFLICT, "UNDER_OCCUPATION")
                }
                tol_world::TerritoryError::HiveTooSmall(_) => {
                    (StatusCode::UNPROCESSABLE_ENTITY, "HIVE_TOO_SMALL")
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
            Self::Conquest(error) => conquest_status(error),
            Self::Kingdom(error) => kingdom_status(error),
            Self::Social(error) => social_status(error),
            Self::Profile(error) => profile_status(error),
            Self::Ally(error) => ally_status(error),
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
            Self::Conquest(error) => match error {
                tol_world::ConquestError::Database(_) | tol_world::ConquestError::Corrupt(_) => {
                    "an internal error occurred".to_string()
                }
                tol_world::ConquestError::Economy(
                    tol_world::EconomyError::Database(_) | tol_world::EconomyError::Corrupt(_),
                ) => "an internal error occurred".to_string(),
                other => other.to_string(),
            },
            Self::Kingdom(error) => match error {
                tol_world::KingdomError::Database(_) | tol_world::KingdomError::Corrupt(_) => {
                    "an internal error occurred".to_string()
                }
                other => other.to_string(),
            },
            Self::Profile(tol_world::ProfileError::Database(_)) => {
                "an internal error occurred".to_string()
            }
            Self::Profile(error) => error.to_string(),
            Self::Social(error) => match error {
                tol_world::SocialError::Database(_) | tol_world::SocialError::Corrupt(_) => {
                    "an internal error occurred".to_string()
                }
                other => other.to_string(),
            },
            Self::Ally(error) => match error {
                tol_world::AllyError::Database(_) => "an internal error occurred".to_string(),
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
        EconomyError::Obstructed => (StatusCode::UNPROCESSABLE_ENTITY, "TILE_OBSTRUCTED"),
        EconomyError::TooClose => (StatusCode::CONFLICT, "TOO_CLOSE"),
        EconomyError::NotHarvestable => (StatusCode::UNPROCESSABLE_ENTITY, "NOT_HARVESTABLE"),
        EconomyError::Depleted => (StatusCode::CONFLICT, "PROP_DEPLETED"),
        EconomyError::StorageFull => (StatusCode::CONFLICT, "STORAGE_FULL"),
        EconomyError::BuildingNotFound => (StatusCode::NOT_FOUND, "BUILDING_NOT_FOUND"),
        EconomyError::OutpostNeedsFrontier => {
            (StatusCode::UNPROCESSABLE_ENTITY, "OUTPOST_NEEDS_FRONTIER")
        }
        EconomyError::OutpostNoResource => {
            (StatusCode::UNPROCESSABLE_ENTITY, "OUTPOST_NO_RESOURCE")
        }
        EconomyError::OutpostTooClose => (StatusCode::UNPROCESSABLE_ENTITY, "OUTPOST_TOO_CLOSE"),
        EconomyError::OutpostLimit => (StatusCode::CONFLICT, "OUTPOST_LIMIT"),
        EconomyError::HomelandFixed => (StatusCode::CONFLICT, "HOMELAND_FIXED"),
        EconomyError::RelocationUnavailable => (StatusCode::CONFLICT, "RELOCATION_UNAVAILABLE"),
        EconomyError::BuildingBusy => (StatusCode::CONFLICT, "BUILDING_BUSY"),
        EconomyError::AlreadyQueued => (StatusCode::CONFLICT, "ALREADY_QUEUED"),
        EconomyError::NotDamaged => (StatusCode::CONFLICT, "NOT_DAMAGED"),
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

fn conquest_status(error: &tol_world::ConquestError) -> (StatusCode, &'static str) {
    use tol_world::ConquestError as E;

    match error {
        E::Economy(inner) => economy_status(inner),
        E::NoSettlement => (StatusCode::NOT_FOUND, "SETTLEMENT_NOT_FOUND"),
        E::InvalidProvince => (StatusCode::UNPROCESSABLE_ENTITY, "INVALID_PROVINCE"),
        E::OutOfBounds => (StatusCode::BAD_REQUEST, "TILE_OUT_OF_BOUNDS"),
        E::NothingToSiege => (StatusCode::UNPROCESSABLE_ENTITY, "NOTHING_TO_SIEGE"),
        E::AmbiguousTarget => (StatusCode::UNPROCESSABLE_ENTITY, "AMBIGUOUS_TARGET"),
        E::SameKingdom => (StatusCode::CONFLICT, "SAME_KINGDOM"),
        E::NoWar => (StatusCode::CONFLICT, "NO_WAR"),
        E::NoIntel => (StatusCode::CONFLICT, "NO_INTEL"),
        E::NoArmyPresent => (StatusCode::CONFLICT, "NO_ARMY_PRESENT"),
        E::TargetProtected => (StatusCode::CONFLICT, "TERRITORY_PROTECTED"),
        E::HomelandShielded => (StatusCode::CONFLICT, "HOMELAND_SHIELDED"),
        E::HomelandCooldown => (StatusCode::CONFLICT, "HOMELAND_COOLDOWN"),
        E::AlreadyUnderSiege => (StatusCode::CONFLICT, "ALREADY_UNDER_SIEGE"),
        E::TileNotOwned => (StatusCode::FORBIDDEN, "TILE_NOT_OWNED"),
        E::HomelandTile => (StatusCode::CONFLICT, "HOMELAND_TILE"),
        E::TileInUse => (StatusCode::CONFLICT, "TILE_IN_USE"),
        E::SettlementTile => (StatusCode::CONFLICT, "SETTLEMENT_TILE"),
        E::ProvinceNotFound => (StatusCode::NOT_FOUND, "PROVINCE_NOT_FOUND"),
        E::SiegeNotFound => (StatusCode::NOT_FOUND, "SIEGE_NOT_FOUND"),
        E::Database(_) | E::Corrupt(_) => (StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR"),
    }
}

fn ally_status(error: &tol_world::AllyError) -> (StatusCode, &'static str) {
    use tol_world::AllyError as E;

    match error {
        E::AllianceNotFound => (StatusCode::NOT_FOUND, "ALLIANCE_NOT_FOUND"),
        E::NotAllianceParty => (StatusCode::FORBIDDEN, "NOT_ALLIANCE_PARTY"),
        E::TileNotOwned => (StatusCode::FORBIDDEN, "TILE_NOT_OWNED"),
        E::NoSettlement => (StatusCode::NOT_FOUND, "SETTLEMENT_NOT_FOUND"),
        E::BadRadius => (StatusCode::UNPROCESSABLE_ENTITY, "BAD_RADIUS"),
        E::Database(_) => (StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR"),
    }
}

fn profile_status(error: &tol_world::ProfileError) -> (StatusCode, &'static str) {
    use tol_world::ProfileError as E;
    match error {
        E::InvalidName(_) => (StatusCode::UNPROCESSABLE_ENTITY, "INVALID_NAME"),
        E::NameTaken => (StatusCode::CONFLICT, "NAME_TAKEN"),
        E::NameCooldown(_) => (StatusCode::CONFLICT, "NAME_COOLDOWN"),
        E::NotFound => (StatusCode::NOT_FOUND, "PLAYER_NOT_FOUND"),
        E::UnknownAchievement => (StatusCode::NOT_FOUND, "UNKNOWN_ACHIEVEMENT"),
        E::NothingToClaim => (StatusCode::CONFLICT, "NOTHING_TO_CLAIM"),
        E::InvalidProfile(_) => (StatusCode::UNPROCESSABLE_ENTITY, "INVALID_PROFILE"),
        E::Database(_) => (StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR"),
    }
}

fn social_status(error: &tol_world::SocialError) -> (StatusCode, &'static str) {
    use tol_world::SocialError as E;

    match error {
        E::NoSettlement => (StatusCode::NOT_FOUND, "SETTLEMENT_NOT_FOUND"),
        E::PlayerNotFound => (StatusCode::NOT_FOUND, "PLAYER_NOT_FOUND"),
        E::SelfTarget => (StatusCode::UNPROCESSABLE_ENTITY, "SELF_TARGET"),
        E::NotLeader => (StatusCode::FORBIDDEN, "NOT_LEADER"),
        E::TargetNotLeader => (StatusCode::UNPROCESSABLE_ENTITY, "TARGET_NOT_LEADER"),
        E::Oathbreaker => (StatusCode::CONFLICT, "OATHBREAKER"),
        E::TermInvalid => (StatusCode::UNPROCESSABLE_ENTITY, "TERM_INVALID"),
        E::TributeInvalid => (StatusCode::UNPROCESSABLE_ENTITY, "TRIBUTE_INVALID"),
        E::TooManyAlliances => (StatusCode::CONFLICT, "TOO_MANY_ALLIANCES"),
        E::WarBetween => (StatusCode::CONFLICT, "WAR_BETWEEN"),
        E::AlreadyAllied => (StatusCode::CONFLICT, "ALREADY_ALLIED"),
        E::ProposalNotFound => (StatusCode::NOT_FOUND, "PROPOSAL_NOT_FOUND"),
        E::ProposalNotPending => (StatusCode::CONFLICT, "PROPOSAL_NOT_PENDING"),
        E::NotProposalTarget => (StatusCode::FORBIDDEN, "NOT_PROPOSAL_TARGET"),
        E::InsufficientResources => (StatusCode::CONFLICT, "INSUFFICIENT_RESOURCES"),
        E::AllianceNotFound => (StatusCode::NOT_FOUND, "ALLIANCE_NOT_FOUND"),
        E::NotAllianceParty => (StatusCode::FORBIDDEN, "NOT_ALLIANCE_PARTY"),
        E::ChatBodyInvalid => (StatusCode::UNPROCESSABLE_ENTITY, "CHAT_BODY_INVALID"),
        E::ChatRateLimited => (StatusCode::TOO_MANY_REQUESTS, "CHAT_RATE_LIMITED"),
        E::ChatMuted => (StatusCode::FORBIDDEN, "CHAT_MUTED"),
        E::ChatForbidden => (StatusCode::FORBIDDEN, "CHAT_FORBIDDEN"),
        E::MessageNotFound => (StatusCode::NOT_FOUND, "MESSAGE_NOT_FOUND"),
        E::DmAwaitingAccept => (StatusCode::CONFLICT, "DM_AWAITING_ACCEPT"),
        E::DmBlocked => (StatusCode::FORBIDDEN, "DM_BLOCKED"),
        E::DmYouBlocked => (StatusCode::CONFLICT, "DM_YOU_BLOCKED"),
        E::DmNoRequest => (StatusCode::NOT_FOUND, "DM_NO_REQUEST"),
        E::AlreadyReported => (StatusCode::CONFLICT, "ALREADY_REPORTED"),
        E::Database(_) | E::Corrupt(_) => (StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR"),
    }
}

fn kingdom_status(error: &tol_world::KingdomError) -> (StatusCode, &'static str) {
    use tol_world::KingdomError as E;

    match error {
        E::NoSettlement => (StatusCode::NOT_FOUND, "SETTLEMENT_NOT_FOUND"),
        E::AlreadyInKingdom => (StatusCode::CONFLICT, "ALREADY_IN_KINGDOM"),
        E::NotInKingdom => (StatusCode::CONFLICT, "NOT_IN_KINGDOM"),
        E::NotRuler => (StatusCode::FORBIDDEN, "NOT_RULER"),
        E::NameInvalid => (StatusCode::UNPROCESSABLE_ENTITY, "NAME_INVALID"),
        E::NameTaken => (StatusCode::CONFLICT, "NAME_TAKEN"),
        E::AccountTooNew => (StatusCode::FORBIDDEN, "ACCOUNT_TOO_NEW"),
        E::KingdomFull => (StatusCode::CONFLICT, "KINGDOM_FULL"),
        E::NoInvite => (StatusCode::NOT_FOUND, "NO_INVITE"),
        E::PlayerNotFound => (StatusCode::NOT_FOUND, "PLAYER_NOT_FOUND"),
        E::PlayerUnavailable => (StatusCode::CONFLICT, "PLAYER_UNAVAILABLE"),
        E::SelfTarget => (StatusCode::UNPROCESSABLE_ENTITY, "SELF_TARGET"),
        E::KingdomNotFound => (StatusCode::NOT_FOUND, "KINGDOM_NOT_FOUND"),
        E::TruceActive => (StatusCode::CONFLICT, "TRUCE_ACTIVE"),
        E::TooManyWars => (StatusCode::CONFLICT, "TOO_MANY_WARS"),
        E::TooFar => (StatusCode::UNPROCESSABLE_ENTITY, "TOO_FAR"),
        E::Unfair => (StatusCode::CONFLICT, "UNFAIR_WAR"),
        E::TargetProtected => (StatusCode::CONFLICT, "TERRITORY_PROTECTED"),
        E::Vassalage => (StatusCode::CONFLICT, "VASSALAGE"),
        E::PolicyForbids => (StatusCode::FORBIDDEN, "POLICY_FORBIDS"),
        E::PolicyInvalid(_) => (StatusCode::UNPROCESSABLE_ENTITY, "POLICY_INVALID"),
        E::Allied => (StatusCode::CONFLICT, "ALLIED"),
        E::Backstab => (StatusCode::CONFLICT, "BACKSTAB_COOLDOWN"),
        E::WarNotFound => (StatusCode::NOT_FOUND, "WAR_NOT_FOUND"),
        E::WarNotActive => (StatusCode::CONFLICT, "WAR_NOT_ACTIVE"),
        E::TreatyNotFound => (StatusCode::NOT_FOUND, "TREATY_NOT_FOUND"),
        E::TreatyNotPending => (StatusCode::CONFLICT, "TREATY_NOT_PENDING"),
        E::NotTreatyTarget => (StatusCode::FORBIDDEN, "NOT_TREATY_TARGET"),
        E::InvalidTreaty(_) => (StatusCode::UNPROCESSABLE_ENTITY, "INVALID_TREATY"),
        E::CessionCooldown => (StatusCode::CONFLICT, "CESSION_COOLDOWN"),
        E::ProvinceNotFound => (StatusCode::NOT_FOUND, "PROVINCE_NOT_FOUND"),
        E::Collapsed => (StatusCode::CONFLICT, "KINGDOM_COLLAPSED"),
        E::Database(_) | E::Corrupt(_) => (StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR"),
    }
}

fn military_status(error: &tol_world::MilitaryError) -> (StatusCode, &'static str) {
    use tol_world::MilitaryError;

    match error {
        MilitaryError::Economy(inner) => economy_status(inner),
        MilitaryError::Conquest(inner) => conquest_status(inner),
        MilitaryError::NoWar => (StatusCode::CONFLICT, "NO_WAR"),
        MilitaryError::NoLiveBattle => (StatusCode::NOT_FOUND, "NO_LIVE_BATTLE"),
        MilitaryError::OrderRateLimited => (StatusCode::TOO_MANY_REQUESTS, "ORDER_RATE_LIMITED"),
        MilitaryError::OrderRejected(_) => (StatusCode::UNPROCESSABLE_ENTITY, "ORDER_REJECTED"),
        MilitaryError::ArmyNotFound => (StatusCode::NOT_FOUND, "ARMY_NOT_FOUND"),
        MilitaryError::BattleNotFound => (StatusCode::NOT_FOUND, "BATTLE_NOT_FOUND"),
        MilitaryError::ArmyNotIdle => (StatusCode::CONFLICT, "ARMY_NOT_IDLE"),
        MilitaryError::ArmyNotReady => (StatusCode::CONFLICT, "ARMY_NOT_READY"),
        MilitaryError::ArmyNotAtSettlement => (StatusCode::CONFLICT, "ARMY_NOT_AT_SETTLEMENT"),
        MilitaryError::SupplyExceeded => (StatusCode::CONFLICT, "SUPPLY_EXCEEDED"),
        MilitaryError::NeedsTrainingBuilding => (StatusCode::CONFLICT, "NEEDS_TRAINING_BUILDING"),
        MilitaryError::TrainingQueueFull => (StatusCode::CONFLICT, "TRAINING_QUEUE_FULL"),
        MilitaryError::TrainingBatchNotFound => (StatusCode::NOT_FOUND, "TRAINING_BATCH_NOT_FOUND"),
        MilitaryError::CannotMerge => (StatusCode::CONFLICT, "CANNOT_MERGE"),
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
        if let Self::Conquest(
            error @ (tol_world::ConquestError::Database(_) | tol_world::ConquestError::Corrupt(_)),
        ) = &self
        {
            tracing::error!(error = ?error, "conquest failure");
        }
        if let Self::Kingdom(
            error @ (tol_world::KingdomError::Database(_) | tol_world::KingdomError::Corrupt(_)),
        ) = &self
        {
            tracing::error!(error = ?error, "kingdom failure");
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
