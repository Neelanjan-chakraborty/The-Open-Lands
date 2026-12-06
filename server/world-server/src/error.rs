use thiserror::Error;

#[derive(Debug, Error)]
pub enum WorldError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("invalid world configuration: {0}")]
    Config(#[from] tol_config::ConfigError),
    #[error("world chunk ({x}, {y}) is outside the world bounds")]
    ChunkOutOfBounds { x: i32, y: i32 },
    #[error("tile ({q}, {r}) is outside the world bounds")]
    TileOutOfBounds { q: i32, r: i32 },
    #[error("invalid terrain code {0}")]
    InvalidTerrain(i16),
    #[error("invalid resource code {0}")]
    InvalidResource(i16),
    #[error("invalid richness {0}")]
    InvalidRichness(i16),
}

/// Gameplay rejections from settlement founding and territory claiming.
#[derive(Debug, Error)]
pub enum TerritoryError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    World(#[from] WorldError),
    #[error("you already have a settlement")]
    AlreadySettled,
    #[error("settlement not found")]
    SettlementNotFound,
    #[error("no valid settlement location is available")]
    InvalidLocation,
    #[error("settlements cannot be founded on water")]
    Water,
    #[error("that tile is already occupied")]
    Occupied,
    #[error("too close to another settlement")]
    TooClose,
    #[error("starting territory overlaps another player's territory")]
    TerritoryOverlap,
    #[error("that territory is protected")]
    Protected,
    #[error("that tile is already owned")]
    AlreadyOwned,
    #[error("the tile is not connected to your supply network")]
    NoSupplyConnection,
    #[error("the tile is too far from your supply network")]
    TooFarFromSupply,
    #[error("not enough gold")]
    InsufficientGold,
}

/// Gameplay rejections from the economy and construction commands.
#[derive(Debug, Error)]
pub enum EconomyError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("settlement not found")]
    SettlementNotFound,
    #[error("invalid location")]
    InvalidLocation,
    #[error("you do not own that tile")]
    TileNotOwned,
    #[error("buildings cannot be placed on water")]
    Water,
    #[error("that tile is occupied")]
    TileOccupied,
    #[error("building not found")]
    BuildingNotFound,
    #[error("relocation is only available once, during refuge")]
    RelocationUnavailable,
    #[error("that building has construction in progress")]
    BuildingBusy,
    #[error("that upgrade is already queued")]
    AlreadyQueued,
    #[error("construction item not found")]
    QueueItemNotFound,
    #[error("construction item can no longer be cancelled")]
    QueueItemNotCancellable,
    #[error(transparent)]
    Rejected(#[from] tol_core::economy::EconomyRejection),
    #[error("corrupt economy state: {0}")]
    Corrupt(&'static str),
}

/// Gameplay rejections from recruitment, movement, and battle queries.
#[derive(Debug, Error)]
pub enum MilitaryError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Economy(#[from] EconomyError),
    #[error("army not found")]
    ArmyNotFound,
    #[error("army is already moving")]
    ArmyNotIdle,
    #[error("army is not ready for new orders yet")]
    ArmyNotReady,
    #[error("army must be at your settlement")]
    ArmyNotAtSettlement,
    #[error("troop counts must be positive and within the order limit")]
    InvalidTroops,
    #[error("not enough army supply capacity")]
    SupplyExceeded,
    #[error("destination is outside the world")]
    InvalidDestination,
    #[error("destination is impassable")]
    Impassable,
    #[error("no route to the destination within range")]
    Unreachable,
    #[error("army is already there")]
    SameTile,
    #[error("that territory is protected")]
    Protected,
    #[error("battle not found")]
    BattleNotFound,
    #[error("corrupt military state: {0}")]
    Corrupt(&'static str),
}
