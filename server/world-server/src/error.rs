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
