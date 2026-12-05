use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::{PlayerId, UserId, WorldId};

/// A player's persistent identity inside one world.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Player {
    pub id: PlayerId,
    pub user_id: UserId,
    pub world_id: WorldId,
    pub display_name: String,
    pub civilization: String,
    pub created_at: DateTime<Utc>,
    pub last_active_at: DateTime<Utc>,
}
