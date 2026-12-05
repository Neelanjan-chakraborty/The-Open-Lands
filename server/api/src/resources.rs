use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgPool};
use tol_config::EconomyConfig;
use tol_model::{PlayerId, ResourceKind};
use tol_protocol::ResourceStockDto;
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

pub async fn load_resources(
    pool: &PgPool,
    player_id: PlayerId,
) -> Result<Vec<ResourceStockDto>, AppError> {
    let rows = sqlx::query_as::<_, ResourceRow>(
        r#"
        SELECT resource, amount, capacity, production_per_hour, updated_at
        FROM player_resources
        WHERE player_id = $1
        ORDER BY resource
        "#,
    )
    .bind(player_id.as_uuid())
    .fetch_all(pool)
    .await?;

    rows.into_iter()
        .map(|row| {
            let resource = ResourceKind::from_code(row.resource)
                .ok_or_else(|| AppError::internal(anyhow::anyhow!("invalid resource code")))?;
            Ok(ResourceStockDto {
                resource,
                amount: row.amount,
                capacity: row.capacity,
                production_per_hour: row.production_per_hour,
                updated_at: row.updated_at,
            })
        })
        .collect()
}

#[derive(Debug, FromRow)]
struct ResourceRow {
    resource: i16,
    amount: i64,
    capacity: i64,
    production_per_hour: i64,
    updated_at: DateTime<Utc>,
}
