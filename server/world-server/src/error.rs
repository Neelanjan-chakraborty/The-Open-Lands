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
