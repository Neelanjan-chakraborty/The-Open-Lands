//! Versioned wire protocol shared by the Axum API and the Bevy client.
//!
//! Database rows are never serialized directly. Routes map domain rows into
//! these DTOs so internal schema changes do not leak to clients.

pub mod auth;
pub mod error;
pub mod player;
pub mod territory;
pub mod world;

pub use auth::{AuthResponse, LoginRequest, RegisterRequest};
pub use error::{ApiError, ApiErrorBody, FieldError};
pub use player::PlayerProfile;
pub use territory::{
    ClaimTileRequest, ClaimTileResponse, FoundSettlementRequest, FoundSettlementResponse,
    ResourceInventoryResponse, ResourceStockDto, SettlementDto, TerritoryResponse,
};
pub use world::{ChunkBatchResponse, ChunkResponse, TileDto, WorldInfoResponse};
