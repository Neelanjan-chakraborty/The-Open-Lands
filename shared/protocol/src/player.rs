use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use tol_model::{PlayerId, UserId, WorldId};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerProfile {
    pub player_id: PlayerId,
    pub user_id: UserId,
    pub world_id: WorldId,
    pub username: String,
    pub display_name: String,
    pub civilization: String,
    pub created_at: DateTime<Utc>,
    pub last_active_at: DateTime<Utc>,
}
