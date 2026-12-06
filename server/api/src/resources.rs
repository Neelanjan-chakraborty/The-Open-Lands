use sqlx::PgPool;
use tol_config::EconomyConfig;
use tol_model::{PlayerId, ResourceKind};
use uuid::Uuid;

use crate::error::AppError;

/// Create any missing resource rows from the configured starting inventory.
/// This is idempotent so existing players created before Phase 2 are healed on
/// their next resource read.
pub async fn ensure_resources(
    pool: &PgPool,
    player_id: PlayerId,
    world_id: Uuid,
    economy: &EconomyConfig,
) -> Result<(), AppError> {
    for kind in ResourceKind::ALL {
        let stock = economy.starting_resources.get(kind);
        sqlx::query(
            r#"
            INSERT INTO player_resources
                (player_id, world_id, resource, amount, capacity, production_per_hour)
            VALUES ($1, $2, $3, $4, $5, $6)
            ON CONFLICT (player_id, resource) DO NOTHING
            "#,
        )
        .bind(player_id.as_uuid())
        .bind(world_id)
        .bind(kind.code())
        .bind(stock.amount)
        .bind(stock.capacity)
        .bind(stock.production_per_hour)
        .execute(pool)
        .await?;
    }
    Ok(())
}
