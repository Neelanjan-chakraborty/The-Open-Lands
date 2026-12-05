use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    ids::{PlayerId, SettlementId, WorldId},
    world::AxialCoord,
};

/// A player's capital in the persistent world.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settlement {
    pub id: SettlementId,
    pub world_id: WorldId,
    pub player_id: PlayerId,
    pub tile_id: i64,
    pub name: String,
    pub level: i32,
    pub coord: AxialCoord,
    pub founded_at: DateTime<Utc>,
}
