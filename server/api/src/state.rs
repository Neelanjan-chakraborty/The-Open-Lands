use std::sync::Arc;

use sqlx::PgPool;
use tol_world::WorldService;

use crate::config::AppConfig;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: Arc<AppConfig>,
    pub world: WorldService,
}

impl AppState {
    #[must_use]
    pub fn new(pool: PgPool, config: Arc<AppConfig>, world: WorldService) -> Self {
        Self {
            pool,
            config,
            world,
        }
    }
}
