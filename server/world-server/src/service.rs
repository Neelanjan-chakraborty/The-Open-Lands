use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder};
use tol_config::WorldConfig;
use tol_core::{hex, worldgen};
use tol_model::{
    AxialCoord, ChunkCoord, KingdomId, PlayerId, ResourceKind, TerrainType, WorldChunk, WorldId,
    WorldTile,
};
use uuid::Uuid;

use crate::{WorldError, WorldRecord};

#[derive(Debug, Clone)]
pub struct WorldService {
    pool: PgPool,
    world: WorldRecord,
}

impl WorldService {
    #[must_use]
    pub fn new(pool: PgPool, world: WorldRecord) -> Self {
        Self { pool, world }
    }

    #[must_use]
    pub fn record(&self) -> &WorldRecord {
        &self.world
    }

    #[must_use]
    pub fn config(&self) -> WorldConfig {
        self.world.config()
    }

    #[must_use]
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Return one chunk, materializing and persisting it on first access.
    pub async fn chunk(&self, chunk: ChunkCoord) -> Result<WorldChunk, WorldError> {
        let (min_x, max_x) = self.config().chunk_x_bounds();
        let (min_y, max_y) = self.config().chunk_y_bounds();
        if !(min_x..=max_x).contains(&chunk.x) || !(min_y..=max_y).contains(&chunk.y) {
            return Err(WorldError::ChunkOutOfBounds {
                x: chunk.x,
                y: chunk.y,
            });
        }

        if let Some(existing) = self.load_chunk(chunk).await? {
            let generated = worldgen::generate_chunk(&self.config(), chunk);
            if existing.tiles.len() == generated.len() {
                return Ok(existing);
            }
        }

        self.materialize_chunk(chunk).await
    }

    /// Return one tile, materializing its containing chunk if necessary.
    pub async fn tile(&self, coord: AxialCoord) -> Result<WorldTile, WorldError> {
        if !worldgen::contains(&self.config(), coord) {
            return Err(WorldError::TileOutOfBounds {
                q: coord.q,
                r: coord.r,
            });
        }

        if let Some(tile) = self.load_tile(coord).await? {
            return Ok(tile);
        }

        let chunk = hex::chunk_of(coord, self.world.chunk_size);
        let _ = self.chunk(chunk).await?;

        self.load_tile(coord)
            .await?
            .ok_or(WorldError::TileOutOfBounds {
                q: coord.q,
                r: coord.r,
            })
    }

    async fn load_chunk(&self, chunk: ChunkCoord) -> Result<Option<WorldChunk>, WorldError> {
        let exists: Option<(DateTime<Utc>,)> = sqlx::query_as(
            "SELECT generated_at FROM world_chunks WHERE world_id = $1 AND chunk_x = $2 AND chunk_y = $3",
        )
        .bind(self.world.id)
        .bind(chunk.x)
        .bind(chunk.y)
        .fetch_optional(&self.pool)
        .await?;

        let Some((generated_at,)) = exists else {
            return Ok(None);
        };

        let rows = sqlx::query_as::<_, TileRow>(
            r#"
            SELECT id, q, r, chunk_x, chunk_y, terrain, resource, richness,
                   owner_player_id, kingdom_id, explored, protected_until
            FROM world_tiles
            WHERE world_id = $1 AND chunk_x = $2 AND chunk_y = $3
            ORDER BY q, r
            "#,
        )
        .bind(self.world.id)
        .bind(chunk.x)
        .bind(chunk.y)
        .fetch_all(&self.pool)
        .await?;

        let world_id = self.world.world_id();
        let tiles = rows
            .into_iter()
            .map(|row| row.into_model(world_id))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Some(WorldChunk {
            world_id,
            coord: chunk,
            generated_at,
            tiles,
        }))
    }

    async fn load_tile(&self, coord: AxialCoord) -> Result<Option<WorldTile>, WorldError> {
        let row = sqlx::query_as::<_, TileRow>(
            r#"
            SELECT id, q, r, chunk_x, chunk_y, terrain, resource, richness,
                   owner_player_id, kingdom_id, explored, protected_until
            FROM world_tiles
            WHERE world_id = $1 AND q = $2 AND r = $3
            "#,
        )
        .bind(self.world.id)
        .bind(coord.q)
        .bind(coord.r)
        .fetch_optional(&self.pool)
        .await?;

        row.map(|row| row.into_model(self.world.world_id()))
            .transpose()
    }

    async fn materialize_chunk(&self, chunk: ChunkCoord) -> Result<WorldChunk, WorldError> {
        let config = self.config();
        let generated = worldgen::generate_chunk(&config, chunk);
        let expected = generated.len();

        let mut transaction = self.pool.begin().await?;

        sqlx::query(
            r#"
            INSERT INTO world_chunks (world_id, chunk_x, chunk_y)
            VALUES ($1, $2, $3)
            ON CONFLICT (world_id, chunk_x, chunk_y) DO NOTHING
            "#,
        )
        .bind(self.world.id)
        .bind(chunk.x)
        .bind(chunk.y)
        .execute(&mut *transaction)
        .await?;

        if !generated.is_empty() {
            let mut builder: QueryBuilder<Postgres> = QueryBuilder::new(
                "INSERT INTO world_tiles \
                 (world_id, q, r, chunk_x, chunk_y, terrain, resource, richness, explored) ",
            );
            builder.push_values(&generated, |mut row, (coord, tile)| {
                row.push_bind(self.world.id)
                    .push_bind(coord.q)
                    .push_bind(coord.r)
                    .push_bind(chunk.x)
                    .push_bind(chunk.y)
                    .push_bind(tile.terrain.code())
                    .push_bind(tile.resource.map(ResourceKind::code))
                    .push_bind(i16::from(tile.richness))
                    .push_bind(true);
            });
            builder.push(" ON CONFLICT (world_id, q, r) DO NOTHING");
            builder.build().execute(&mut *transaction).await?;
        }

        let rows = sqlx::query_as::<_, TileRow>(
            r#"
            SELECT id, q, r, chunk_x, chunk_y, terrain, resource, richness,
                   owner_player_id, kingdom_id, explored, protected_until
            FROM world_tiles
            WHERE world_id = $1 AND chunk_x = $2 AND chunk_y = $3
            ORDER BY q, r
            "#,
        )
        .bind(self.world.id)
        .bind(chunk.x)
        .bind(chunk.y)
        .fetch_all(&mut *transaction)
        .await?;

        let (generated_at,): (DateTime<Utc>,) = sqlx::query_as(
            "SELECT generated_at FROM world_chunks WHERE world_id = $1 AND chunk_x = $2 AND chunk_y = $3",
        )
        .bind(self.world.id)
        .bind(chunk.x)
        .bind(chunk.y)
        .fetch_one(&mut *transaction)
        .await?;

        let world_id = self.world.world_id();
        let tiles = rows
            .into_iter()
            .map(|row| row.into_model(world_id))
            .collect::<Result<Vec<_>, _>>()?;

        if tiles.len() != expected {
            return Err(WorldError::Database(sqlx::Error::Protocol(format!(
                "chunk materialization expected {expected} tiles but found {}",
                tiles.len()
            ))));
        }

        transaction.commit().await?;

        Ok(WorldChunk {
            world_id,
            coord: chunk,
            generated_at,
            tiles,
        })
    }
}

#[derive(Debug, FromRow)]
struct TileRow {
    id: i64,
    q: i32,
    r: i32,
    chunk_x: i32,
    chunk_y: i32,
    terrain: i16,
    resource: Option<i16>,
    richness: i16,
    owner_player_id: Option<Uuid>,
    kingdom_id: Option<Uuid>,
    explored: bool,
    protected_until: Option<DateTime<Utc>>,
}

impl TileRow {
    fn into_model(self, world_id: WorldId) -> Result<WorldTile, WorldError> {
        let terrain =
            TerrainType::from_code(self.terrain).ok_or(WorldError::InvalidTerrain(self.terrain))?;
        let resource = match self.resource {
            Some(code) => {
                Some(ResourceKind::from_code(code).ok_or(WorldError::InvalidResource(code))?)
            }
            None => None,
        };
        let richness =
            u8::try_from(self.richness).map_err(|_| WorldError::InvalidRichness(self.richness))?;

        Ok(WorldTile {
            id: self.id,
            world_id,
            q: self.q,
            r: self.r,
            chunk_x: self.chunk_x,
            chunk_y: self.chunk_y,
            terrain,
            resource,
            richness,
            owner_player_id: self.owner_player_id.map(PlayerId::from_uuid),
            kingdom_id: self.kingdom_id.map(KingdomId::from_uuid),
            explored: self.explored,
            protected_until: self.protected_until,
        })
    }
}
