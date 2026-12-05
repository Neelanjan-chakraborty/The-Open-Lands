//! Shared domain model for The Open Lands.
//!
//! This crate contains plain data types used by both the Android client and the
//! authoritative server. It deliberately has no Bevy, Tokio, or SQLx dependency.

pub mod ids;
pub mod player;
pub mod resources;
pub mod settlement;
pub mod terrain;
pub mod world;

pub use ids::{AllianceId, KingdomId, PlayerId, SettlementId, UserId, WorldId};
pub use player::Player;
pub use resources::{ResourceInventory, ResourceKind, ResourceStock};
pub use settlement::Settlement;
pub use terrain::{TerrainResourceProfile, TerrainType};
pub use world::{AxialCoord, ChunkCoord, World, WorldChunk, WorldTile};
