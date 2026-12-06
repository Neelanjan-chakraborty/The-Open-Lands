//! Shared domain model for The Open Lands.
//!
//! This crate contains plain data types used by both the Android client and the
//! authoritative server. It deliberately has no Bevy, Tokio, or SQLx dependency.

pub mod building;
pub mod ids;
pub mod military;
pub mod player;
pub mod resources;
pub mod settlement;
pub mod terrain;
pub mod territory;
pub mod world;

pub use building::{Building, BuildingKind, QueueItem, QueueKind};
pub use ids::{
    AllianceId, ArmyId, BattleId, BuildingId, KingdomId, PlayerId, QueueItemId, SettlementId,
    UserId, WorldId,
};
pub use military::{Army, ArmyStatus, BattleReport, Troops, UnitKind};
pub use player::Player;
pub use resources::{ResourceInventory, ResourceKind, ResourceStock};
pub use settlement::Settlement;
pub use terrain::{TerrainResourceProfile, TerrainType};
pub use territory::{
    KingdomRole, ProvinceCoord, ProvinceStatus, SiegeKind, SiegeStatus, TileClass, TreatyKind,
    TreatySide, TreatyTerms,
};
pub use world::{AxialCoord, ChunkCoord, World, WorldChunk, WorldTile};
