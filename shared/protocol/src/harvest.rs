use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Harvest one prop of a tile you own (`prop` is its index in the tile's deterministic prop list).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarvestRequest {
    pub q: i32,
    pub r: i32,
    pub prop: u8,
}

/// A prop that is currently gone and when it grows back.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DepletedPropDto {
    pub q: i32,
    pub r: i32,
    pub prop: u8,
    pub respawn_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DepletedPropsResponse {
    pub props: Vec<DepletedPropDto>,
}

/// A tile worn by marching armies (a desire path), with its current wear.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrafficTileDto {
    pub q: i32,
    pub r: i32,
    pub wear: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrafficResponse {
    pub tiles: Vec<TrafficTileDto>,
}
