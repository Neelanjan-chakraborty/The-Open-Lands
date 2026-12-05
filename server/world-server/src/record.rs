use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgPool};
use tol_config::WorldConfig;
use tol_model::{World, WorldId};
use uuid::Uuid;

use crate::WorldError;

#[derive(Debug, Clone, FromRow)]
pub struct WorldRecord {
    pub id: Uuid,
    pub name: String,
    pub seed: i64,
    pub width: i32,
    pub height: i32,
    pub chunk_size: i32,
    pub created_at: DateTime<Utc>,
}

impl WorldRecord {
    #[must_use]
    pub fn world_id(&self) -> WorldId {
        WorldId::from_uuid(self.id)
    }

    #[must_use]
    pub fn config(&self) -> WorldConfig {
        WorldConfig {
            seed: self.seed,
            width: self.width,
            height: self.height,
            chunk_size: self.chunk_size,
        }
    }

    #[must_use]
    pub fn chunks_x(&self) -> i32 {
        (self.width + self.chunk_size - 1) / self.chunk_size
    }

    #[must_use]
    pub fn chunks_y(&self) -> i32 {
        (self.height + self.chunk_size - 1) / self.chunk_size
    }

    #[must_use]
    pub fn to_domain(&self) -> World {
        World {
            id: self.world_id(),
            name: self.name.clone(),
            seed: self.seed,
            width: self.width,
            height: self.height,
            chunk_size: self.chunk_size,
            created_at: self.created_at,
        }
    }
}

pub(crate) async fn ensure_world(
    pool: &PgPool,
    name: &str,
    config: &WorldConfig,
) -> Result<WorldRecord, WorldError> {
    config.validate()?;

    let id = Uuid::now_v7();
    let record = sqlx::query_as::<_, WorldRecord>(
        r#"
        INSERT INTO worlds (id, name, seed, width, height, chunk_size)
        VALUES ($1, $2, $3, $4, $5, $6)
        ON CONFLICT (name) DO UPDATE SET name = EXCLUDED.name
        RETURNING id, name, seed, width, height, chunk_size, created_at
        "#,
    )
    .bind(id)
    .bind(name)
    .bind(config.seed)
    .bind(config.width)
    .bind(config.height)
    .bind(config.chunk_size)
    .fetch_one(pool)
    .await?;

    if record.seed != config.seed
        || record.width != config.width
        || record.height != config.height
        || record.chunk_size != config.chunk_size
    {
        tracing::warn!(
            world = %record.name,
            "database world configuration differs from environment defaults; using database values"
        );
    }

    Ok(record)
}
