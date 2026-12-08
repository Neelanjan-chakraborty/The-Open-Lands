use std::{collections::HashSet, sync::Arc};

use chrono::{DateTime, Utc};
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder, Transaction};
use tol_config::{EconomyConfig, WorldConfig};
use tol_core::{hex, rules, worldgen};
use tol_model::{
    AxialCoord, ChunkCoord, KingdomId, PlayerId, ResourceKind, Settlement, SettlementId,
    TerrainType, WorldChunk, WorldId, WorldTile,
};
use uuid::Uuid;

use crate::{Clock, EconomyError, SystemClock, TerritoryError, WorldError, WorldRecord};

#[derive(Debug, Clone)]
pub struct WorldService {
    pool: PgPool,
    world: WorldRecord,
    economy: Arc<EconomyConfig>,
    clock: Arc<dyn Clock>,
    pub(crate) live: Arc<crate::LiveRegistry>,
}

impl WorldService {
    #[must_use]
    pub fn new(pool: PgPool, world: WorldRecord, economy: EconomyConfig) -> Self {
        Self {
            pool,
            world,
            economy: Arc::new(economy),
            clock: Arc::new(SystemClock),
            live: Arc::new(crate::LiveRegistry::new(true)),
        }
    }

    /// Tests drive live battles tick by tick instead of in real time.
    #[must_use]
    pub fn with_manual_live(mut self) -> Self {
        self.live = Arc::new(crate::LiveRegistry::new(false));
        self
    }

    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    #[must_use]
    pub fn now(&self) -> DateTime<Utc> {
        self.clock.now()
    }

    pub(crate) fn economy_arc(&self) -> Arc<EconomyConfig> {
        Arc::clone(&self.economy)
    }

    #[must_use]
    pub fn economy(&self) -> &EconomyConfig {
        &self.economy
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

    /// Found a settlement and grant its starting territory.
    pub async fn found_settlement(
        &self,
        player_id: PlayerId,
        name: String,
        requested: Option<AxialCoord>,
        protected_until: DateTime<Utc>,
    ) -> Result<FoundSettlementOutcome, TerritoryError> {
        let config = self.config();
        let coord = match requested {
            Some(coord) => {
                let tile = worldgen::generate_tile(&config, coord)
                    .ok_or(TerritoryError::InvalidLocation)?;
                if !tile.terrain.is_claimable() {
                    return Err(TerritoryError::Water);
                }
                coord
            }
            None => self.choose_spawn().await?,
        };

        self.materialize_region(coord, rules::STARTING_TERRITORY_RADIUS)
            .await?;

        let mut transaction = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("settlement:{}", self.world.id))
            .execute(&mut *transaction)
            .await?;

        let existing: Option<(Uuid,)> =
            sqlx::query_as("SELECT id FROM settlements WHERE player_id = $1")
                .bind(player_id.as_uuid())
                .fetch_optional(&mut *transaction)
                .await?;
        if existing.is_some() {
            return Err(TerritoryError::AlreadySettled);
        }

        let settlement_coords = self.settlement_coords(&mut transaction).await?;
        let nearest = settlement_coords
            .iter()
            .map(|other| hex::distance(coord, *other))
            .min();
        let generated =
            worldgen::generate_tile(&config, coord).ok_or(TerritoryError::InvalidLocation)?;
        rules::validate_settlement(&rules::SettlementCheck {
            in_bounds: true,
            terrain: generated.terrain,
            occupied: false,
            nearest_settlement_distance: nearest,
        })
        .map_err(|rejection| match rejection {
            rules::SettlementRejection::TooClose => TerritoryError::TooClose,
            rules::SettlementRejection::Water => TerritoryError::Water,
            rules::SettlementRejection::Occupied => TerritoryError::Occupied,
            rules::SettlementRejection::OutOfBounds => TerritoryError::InvalidLocation,
        })?;

        let target = self.load_tile_for_update(&mut transaction, coord).await?;
        if target.owner_player_id.is_some() {
            return Err(TerritoryError::Occupied);
        }

        let mut granted_tiles = Vec::new();
        let mut settlement_tile_id = None;
        for tile_coord in hex::spiral(coord, rules::STARTING_TERRITORY_RADIUS) {
            if !worldgen::contains(&config, tile_coord) {
                continue;
            }
            let row = self
                .load_tile_for_update(&mut transaction, tile_coord)
                .await?;
            if row.owner_player_id.is_some() {
                return Err(TerritoryError::TerritoryOverlap);
            }
            if tile_coord == coord {
                settlement_tile_id = Some(row.id);
            }
            let tile = row.into_model(self.world.world_id())?;
            if tile.terrain.is_claimable() {
                granted_tiles.push(tile);
            }
        }
        let tile_id = settlement_tile_id.ok_or(TerritoryError::InvalidLocation)?;

        let settlement_id = SettlementId::new();
        let (founded_at,): (DateTime<Utc>,) = sqlx::query_as(
            r#"
            INSERT INTO settlements (id, world_id, player_id, tile_id, name)
            VALUES ($1, $2, $3, $4, $5)
            RETURNING founded_at
            "#,
        )
        .bind(settlement_id.as_uuid())
        .bind(self.world.id)
        .bind(player_id.as_uuid())
        .bind(tile_id)
        .bind(&name)
        .fetch_one(&mut *transaction)
        .await?;

        for tile in &granted_tiles {
            sqlx::query(
                r#"
                UPDATE world_tiles
                SET owner_player_id = $1, protected_until = $2, explored = TRUE
                WHERE id = $3 AND owner_player_id IS NULL
                "#,
            )
            .bind(player_id.as_uuid())
            .bind(protected_until)
            .bind(tile.id)
            .execute(&mut *transaction)
            .await?;

            sqlx::query(
                r#"
                INSERT INTO territory_ownership
                    (world_id, tile_id, player_id, claim_reason)
                VALUES ($1, $2, $3, 'settlement')
                "#,
            )
            .bind(self.world.id)
            .bind(tile.id)
            .bind(player_id.as_uuid())
            .execute(&mut *transaction)
            .await?;
        }

        for tile in &granted_tiles {
            sqlx::query("UPDATE world_tiles SET tile_class = 'homeland' WHERE id = $1")
                .bind(tile.id)
                .execute(&mut *transaction)
                .await?;
        }
        let mut seen_provinces = HashSet::new();
        let mut noted = vec![coord];
        noted.extend(
            granted_tiles
                .iter()
                .map(|tile| AxialCoord::new(tile.q, tile.r)),
        );
        for tile in noted {
            if seen_provinces.insert(tol_core::province::province_of(tile)) {
                self.note_claim(&mut transaction, tile, player_id.as_uuid(), true)
                    .await?;
            }
        }

        sqlx::query(
            r#"
            INSERT INTO game_events (world_id, player_id, event_type, payload)
            VALUES ($1, $2, 'settlement.founded', $3)
            "#,
        )
        .bind(self.world.id)
        .bind(player_id.as_uuid())
        .bind(serde_json::json!({
            "settlement_id": settlement_id,
            "name": name,
            "q": coord.q,
            "r": coord.r,
            "granted_tiles": granted_tiles.len(),
        }))
        .execute(&mut *transaction)
        .await?;

        transaction.commit().await?;

        for tile in &mut granted_tiles {
            tile.owner_player_id = Some(player_id);
            tile.protected_until = Some(protected_until);
        }

        Ok(FoundSettlementOutcome {
            settlement: Settlement {
                id: settlement_id,
                world_id: self.world.world_id(),
                player_id,
                tile_id,
                name,
                level: 1,
                coord,
                founded_at,
            },
            granted_tiles,
            protected_until,
        })
    }

    /// Claim a single tile adjacent to the player's supplied territory.
    pub async fn claim_tile(
        &self,
        player_id: PlayerId,
        coord: AxialCoord,
    ) -> Result<ClaimOutcome, TerritoryError> {
        if !worldgen::contains(&self.config(), coord) {
            return Err(TerritoryError::InvalidLocation);
        }
        let tile = self.tile(coord).await?;
        if !tile.terrain.is_claimable() {
            return Err(TerritoryError::Water);
        }
        let (mut transaction, ctx) = self.begin_claims(player_id).await?;
        let plan = self
            .check_claim(&mut transaction, player_id, &ctx, coord, false)
            .await?;
        let gold_remaining = Self::charge_gold(&mut transaction, player_id, plan.cost).await?;
        let claimed = self
            .apply_claim(
                &mut transaction,
                player_id,
                coord,
                plan.target,
                (plan.cost, plan.distance),
                Some(gold_remaining),
                false,
            )
            .await?;
        transaction.commit().await?;
        Ok(ClaimOutcome {
            tile: claimed,
            gold_spent: plan.cost,
            gold_remaining,
            distance_from_supply: plan.distance,
        })
    }

    /// Claim a hive: the tile at `center` and its six neighbours, in one purchase at a discount
    /// ([`rules::HIVE_DISCOUNT_PERCENT`]). Tiles that are water, outside the map, owned, protected or out of reach
    /// are left out; fewer than [`rules::HIVE_MIN_TILES`] claimable tiles refuses the whole purchase. All or
    /// nothing: the gold is taken once, and any failure leaves everything as it was.
    pub async fn claim_hive(
        &self,
        player_id: PlayerId,
        center: AxialCoord,
    ) -> Result<HiveOutcome, TerritoryError> {
        let config = self.config();
        let mut land = Vec::new();
        for coord in rules::hive_tiles(center) {
            if worldgen::contains(&config, coord) && self.tile(coord).await?.terrain.is_claimable()
            {
                land.push(coord);
            }
        }
        if land.len() < rules::HIVE_MIN_TILES {
            return Err(TerritoryError::HiveTooSmall(rules::HIVE_MIN_TILES));
        }
        let (mut transaction, ctx) = self.begin_claims(player_id).await?;
        // the tiles closest to my land first, so the block grows outward; the rest follow as it does
        land.sort_by_key(|c| {
            ctx.settlements
                .iter()
                .map(|s| hex::distance(*c, *s))
                .min()
                .unwrap_or(i32::MAX)
        });
        let (mut claimed, mut total, mut singles) = (Vec::new(), 0_i64, 0_i64);
        let mut pending = land;
        while !pending.is_empty() {
            let mut left = Vec::new();
            let before = claimed.len();
            for coord in pending {
                match self
                    .check_claim(&mut transaction, player_id, &ctx, coord, true)
                    .await
                {
                    Ok(plan) => {
                        total += plan.cost;
                        singles += plan.single_cost;
                        let tile = self
                            .apply_claim(
                                &mut transaction,
                                player_id,
                                coord,
                                plan.target,
                                (plan.cost, plan.distance),
                                None,
                                true,
                            )
                            .await?;
                        claimed.push(tile);
                    }
                    // not claimable right now; one that only lacked a neighbour may follow the others
                    Err(TerritoryError::NoSupplyConnection) => left.push(coord),
                    Err(
                        TerritoryError::AlreadyOwned
                        | TerritoryError::Protected
                        | TerritoryError::UnderOccupation
                        | TerritoryError::TooFarFromSupply,
                    ) => {}
                    Err(other) => return Err(other),
                }
            }
            if claimed.len() == before {
                break;
            }
            pending = left;
        }
        if claimed.len() < rules::HIVE_MIN_TILES {
            return Err(TerritoryError::HiveTooSmall(rules::HIVE_MIN_TILES));
        }
        let gold_remaining = Self::charge_gold(&mut transaction, player_id, total).await?;
        transaction.commit().await?;
        Ok(HiveOutcome {
            tiles: claimed,
            gold_spent: total,
            gold_remaining,
            saved: singles - total,
        })
    }

    /// Open the claim transaction: settle the player's economy, check the kingdom's expansion policy and read
    /// where the capital is.
    async fn begin_claims(
        &self,
        player_id: PlayerId,
    ) -> Result<(Transaction<'static, Postgres>, ClaimContext), TerritoryError> {
        let (mut transaction, settlement_level, in_refuge) = self
            .begin_settled_for_claim(player_id)
            .await
            .map_err(|error| match error {
                EconomyError::SettlementNotFound => TerritoryError::NoSupplyConnection,
                EconomyError::Database(error) => TerritoryError::Database(error),
                other => TerritoryError::Database(sqlx::Error::Protocol(other.to_string())),
            })?;
        if let Some((kingdom, role)) =
            Self::role_in_kingdom(&mut transaction, player_id.as_uuid()).await?
            && role == "member"
            && self
                .active_policy(&mut transaction, kingdom, tol_core::policy::EXPANSION)
                .await?
                .as_str()
                == Some("governors")
        {
            return Err(TerritoryError::PolicyForbids);
        }
        let rows: Vec<(i32, i32)> = sqlx::query_as(
            r#"
            SELECT t.q, t.r
            FROM settlements s
            JOIN world_tiles t ON t.id = s.tile_id
            WHERE s.player_id = $1
            "#,
        )
        .bind(player_id.as_uuid())
        .fetch_all(&mut *transaction)
        .await?;
        let settlements = rows
            .into_iter()
            .map(|(q, r)| AxialCoord::new(q, r))
            .collect::<Vec<_>>();
        if settlements.is_empty() {
            return Err(TerritoryError::NoSupplyConnection);
        }
        let supply_bonus = self
            .economy()
            .settlement_level(settlement_level)
            .map_or(0, |def| def.supply_bonus);
        Ok((
            transaction,
            ClaimContext {
                settlements,
                supply_bonus,
                in_refuge,
            },
        ))
    }

    /// Every rule for claiming `coord`, in the order the player meets them; nothing is written. `hive` applies the
    /// hive discount to the price.
    async fn check_claim(
        &self,
        transaction: &mut Transaction<'static, Postgres>,
        player_id: PlayerId,
        ctx: &ClaimContext,
        coord: AxialCoord,
        hive: bool,
    ) -> Result<ClaimPlan, TerritoryError> {
        let distance = ctx
            .settlements
            .iter()
            .map(|settlement| hex::distance(coord, *settlement))
            .min()
            .unwrap_or(i32::MAX);
        if distance > rules::max_supply_distance(ctx.supply_bonus) {
            return Err(TerritoryError::TooFarFromSupply);
        }
        let target = self.load_tile_for_update(transaction, coord).await?;
        if target.owner_player_id.is_some() {
            return Err(TerritoryError::AlreadyOwned);
        }
        if target
            .protected_until
            .is_some_and(|until| until > self.now())
        {
            return Err(TerritoryError::Protected);
        }
        if !self
            .has_supply_adjacent(transaction, player_id, coord)
            .await?
        {
            return Err(TerritoryError::NoSupplyConnection);
        }
        let center = tol_core::province::province_of(coord);
        let (occupied,): (bool,) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM sieges s JOIN provinces p ON p.id = s.province_id \
             WHERE s.defender_player_id = $1 AND s.status = 'occupied' \
               AND p.world_id = $2 AND p.center_q = $3 AND p.center_r = $4)",
        )
        .bind(player_id.as_uuid())
        .bind(self.world.id)
        .bind(center.q)
        .bind(center.r)
        .fetch_one(&mut **transaction)
        .await?;
        if occupied {
            return Err(TerritoryError::UnderOccupation);
        }
        let mut cost = rules::claim_cost((distance - 1).max(0));
        if ctx.in_refuge {
            cost = cost * (100 - self.economy().refuge.discount_percent) / 100;
        }
        let restitution: Option<(Option<Uuid>, Option<DateTime<Utc>>)> = sqlx::query_as(
            "SELECT ps.restitution_player_id, ps.restitution_until FROM province_state ps \
             JOIN provinces p ON p.id = ps.province_id \
             WHERE p.world_id = $1 AND p.center_q = $2 AND p.center_r = $3",
        )
        .bind(self.world.id)
        .bind(center.q)
        .bind(center.r)
        .fetch_optional(&mut **transaction)
        .await?;
        if let Some((Some(who), Some(until))) = restitution
            && who == player_id.as_uuid()
            && until > self.now()
        {
            cost = cost * (100 - self.economy().territory.restitution_discount_percent) / 100;
        }
        let single_cost = cost;
        if hive {
            cost = rules::hive_cost(cost);
        }
        Ok(ClaimPlan {
            target,
            distance,
            cost,
            single_cost,
        })
    }

    /// Take `amount` gold, or fail with [`TerritoryError::InsufficientGold`]; returns what is left.
    async fn charge_gold(
        transaction: &mut Transaction<'static, Postgres>,
        player_id: PlayerId,
        amount: i64,
    ) -> Result<i64, TerritoryError> {
        let remaining: Option<(i64,)> = sqlx::query_as(
            r#"
            UPDATE player_resources
            SET amount = amount - $2
            WHERE player_id = $1 AND resource = $3 AND amount >= $2
            RETURNING amount
            "#,
        )
        .bind(player_id.as_uuid())
        .bind(amount)
        .bind(ResourceKind::Gold.code())
        .fetch_optional(&mut **transaction)
        .await?;
        remaining
            .map(|(gold,)| gold)
            .ok_or(TerritoryError::InsufficientGold)
    }

    /// Write one claim: the tile, the ownership ledger, the province bookkeeping and the audit event. The gold is
    /// the caller's business.
    #[allow(clippy::too_many_arguments)]
    async fn apply_claim(
        &self,
        transaction: &mut Transaction<'static, Postgres>,
        player_id: PlayerId,
        coord: AxialCoord,
        target: TileRow,
        (cost, distance): (i64, i32),
        gold_remaining: Option<i64>,
        hive: bool,
    ) -> Result<WorldTile, TerritoryError> {
        sqlx::query(
            r#"
            UPDATE world_tiles
            SET owner_player_id = $1, protected_until = NULL, explored = TRUE
            WHERE id = $2
            "#,
        )
        .bind(player_id.as_uuid())
        .bind(target.id)
        .execute(&mut **transaction)
        .await?;

        sqlx::query(
            r#"
            INSERT INTO territory_ownership
                (world_id, tile_id, player_id, claim_reason)
            VALUES ($1, $2, $3, 'claim')
            "#,
        )
        .bind(self.world.id)
        .bind(target.id)
        .bind(player_id.as_uuid())
        .execute(&mut **transaction)
        .await?;

        self.note_claim(transaction, coord, player_id.as_uuid(), false)
            .await?;

        sqlx::query(
            r#"
            INSERT INTO game_events (world_id, player_id, event_type, payload)
            VALUES ($1, $2, 'territory.claimed', $3)
            "#,
        )
        .bind(self.world.id)
        .bind(player_id.as_uuid())
        .bind(serde_json::json!({
            "tile_id": target.id,
            "q": coord.q,
            "r": coord.r,
            "cost": cost,
            "distance_from_supply": distance,
            "gold_remaining": gold_remaining,
            "hive": hive,
        }))
        .execute(&mut **transaction)
        .await?;

        let mut claimed = target.into_model(self.world.world_id())?;
        claimed.owner_player_id = Some(player_id);
        claimed.protected_until = None;
        Ok(claimed)
    }

    /// The player's capital, if founded.
    pub async fn settlement(
        &self,
        player_id: PlayerId,
    ) -> Result<Option<Settlement>, TerritoryError> {
        let row = sqlx::query_as::<_, SettlementRow>(
            r#"
            SELECT s.id, s.world_id, s.player_id, s.tile_id, s.name, s.level,
                   s.founded_at, t.q, t.r
            FROM settlements s
            JOIN world_tiles t ON t.id = s.tile_id
            WHERE s.player_id = $1
            "#,
        )
        .bind(player_id.as_uuid())
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(SettlementRow::into_model))
    }

    /// Every tile currently owned by the player, ordered by coordinate.
    pub async fn territory(&self, player_id: PlayerId) -> Result<Vec<WorldTile>, TerritoryError> {
        let rows = sqlx::query_as::<_, TileRow>(
            r#"
            SELECT id, q, r, chunk_x, chunk_y, terrain, resource, richness,
                   owner_player_id, kingdom_id, explored, protected_until
            FROM world_tiles
            WHERE world_id = $1 AND owner_player_id = $2
            ORDER BY q, r
            "#,
        )
        .bind(self.world.id)
        .bind(player_id.as_uuid())
        .fetch_all(&self.pool)
        .await?;

        let world_id = self.world.world_id();
        rows.into_iter()
            .map(|row| row.into_model(world_id).map_err(TerritoryError::from))
            .collect()
    }

    async fn choose_spawn(&self) -> Result<AxialCoord, TerritoryError> {
        let config = self.config();
        let existing: Vec<(i32, i32)> = sqlx::query_as(
            r#"
            SELECT t.q, t.r
            FROM settlements s
            JOIN world_tiles t ON t.id = s.tile_id
            WHERE s.world_id = $1
            ORDER BY s.founded_at, s.id
            "#,
        )
        .bind(self.world.id)
        .fetch_all(&self.pool)
        .await?;
        let existing = existing
            .into_iter()
            .map(|(q, r)| AxialCoord::new(q, r))
            .collect::<Vec<_>>();

        let max_radius = config.width.max(config.height).min(256);
        // First choice: open, level, settleable land near the middle of the map (a broad meadow with room around
        // the capital). If the world has none, fall back to the first roomy land from the corner.
        // New players settle beside the latest one, so the world grows as one connected realm (the first player
        // starts near the middle of the map).
        let hub = existing
            .last()
            .copied()
            .unwrap_or_else(|| hex::from_offset(config.width / 2, config.height / 2));
        let passes = [
            (hub, (config.width.min(config.height) / 2 - 8).max(8), true),
            (AxialCoord::new(0, 0), max_radius, false),
        ];
        // The starter camps come first (nearest to the hub first): each has a ring of trees, rocks, ore and
        // berries within reach, so a new settlement can earn what it needs to expand.
        let mut camps = tol_core::props::camp_centres(&config);
        camps.sort_by_key(|c| hex::distance(*c, hub));
        let candidates = camps
            .into_iter()
            .map(|c| (c, true))
            .chain(
                passes
                    .into_iter()
                    .flat_map(|(origin, radius, need_meadow)| {
                        hex::spiral(origin, radius)
                            .into_iter()
                            .map(move |c| (c, need_meadow))
                    }),
            );
        {
            for (coord, need_meadow) in candidates {
                let roomy = hex::spiral(coord, rules::SPAWN_CLEAR_RADIUS)
                    .into_iter()
                    .all(|tile_coord| {
                        worldgen::generate_tile(&config, tile_coord)
                            .is_some_and(|tile| tile.terrain.is_claimable())
                    });
                if !roomy || (need_meadow && !settleable(&config, coord)) {
                    continue;
                }
                let nearest = existing
                    .iter()
                    .map(|other| hex::distance(coord, *other))
                    .min();
                if nearest.is_some_and(|distance| distance < rules::MIN_SETTLEMENT_SPACING) {
                    continue;
                }
                let (taken,): (bool,) = sqlx::query_as(
                    "SELECT EXISTS (SELECT 1 FROM world_tiles WHERE world_id = $1 \
                     AND owner_player_id IS NOT NULL \
                     AND q BETWEEN $2 - 1 AND $2 + 1 AND r BETWEEN $3 - 1 AND $3 + 1)",
                )
                .bind(self.world.id)
                .bind(coord.q)
                .bind(coord.r)
                .fetch_one(&self.pool)
                .await?;
                if !taken {
                    return Ok(coord);
                }
            }
        }

        Err(TerritoryError::InvalidLocation)
    }

    async fn materialize_region(
        &self,
        center: AxialCoord,
        radius: i32,
    ) -> Result<(), TerritoryError> {
        let config = self.config();
        let mut chunks = HashSet::new();
        for coord in hex::spiral(center, radius) {
            if worldgen::contains(&config, coord) {
                chunks.insert(hex::chunk_of(coord, config.chunk_size));
            }
        }
        for chunk in chunks {
            self.chunk(chunk).await?;
        }
        Ok(())
    }

    async fn settlement_coords(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
    ) -> Result<Vec<AxialCoord>, TerritoryError> {
        let rows: Vec<(i32, i32)> = sqlx::query_as(
            r#"
            SELECT t.q, t.r
            FROM settlements s
            JOIN world_tiles t ON t.id = s.tile_id
            WHERE s.world_id = $1
            "#,
        )
        .bind(self.world.id)
        .fetch_all(&mut **transaction)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(q, r)| AxialCoord::new(q, r))
            .collect())
    }

    async fn load_tile_for_update(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        coord: AxialCoord,
    ) -> Result<TileRow, TerritoryError> {
        let row = sqlx::query_as::<_, TileRow>(
            r#"
            SELECT id, q, r, chunk_x, chunk_y, terrain, resource, richness,
                   owner_player_id, kingdom_id, explored, protected_until
            FROM world_tiles
            WHERE world_id = $1 AND q = $2 AND r = $3
            FOR UPDATE
            "#,
        )
        .bind(self.world.id)
        .bind(coord.q)
        .bind(coord.r)
        .fetch_optional(&mut **transaction)
        .await?;
        row.ok_or(TerritoryError::InvalidLocation)
    }

    async fn has_supply_adjacent(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        player_id: PlayerId,
        coord: AxialCoord,
    ) -> Result<bool, TerritoryError> {
        let neighbors = hex::neighbors(coord);
        let exists: (bool,) = sqlx::query_as(
            r#"
            SELECT EXISTS (
                SELECT 1
                FROM world_tiles
                WHERE world_id = $1
                  AND owner_player_id = $2
                  AND (q, r) IN (($3, $4), ($5, $6), ($7, $8), ($9, $10), ($11, $12), ($13, $14))
            )
            "#,
        )
        .bind(self.world.id)
        .bind(player_id.as_uuid())
        .bind(neighbors[0].q)
        .bind(neighbors[0].r)
        .bind(neighbors[1].q)
        .bind(neighbors[1].r)
        .bind(neighbors[2].q)
        .bind(neighbors[2].r)
        .bind(neighbors[3].q)
        .bind(neighbors[3].r)
        .bind(neighbors[4].q)
        .bind(neighbors[4].r)
        .bind(neighbors[5].q)
        .bind(neighbors[5].r)
        .fetch_one(&mut **transaction)
        .await?;
        Ok(exists.0)
    }
}

#[derive(Debug, Clone)]
pub struct FoundSettlementOutcome {
    pub settlement: Settlement,
    pub granted_tiles: Vec<WorldTile>,
    pub protected_until: DateTime<Utc>,
}

/// What a claim transaction knows about the player: where the capital is and what reaches from it.
struct ClaimContext {
    settlements: Vec<AxialCoord>,
    supply_bonus: i32,
    in_refuge: bool,
}

/// A claim that passed every rule: the locked tile row and what it costs.
struct ClaimPlan {
    target: TileRow,
    distance: i32,
    /// What is charged (with the hive discount, if it is a hive).
    cost: i64,
    /// What the tile costs bought on its own.
    single_cost: i64,
}

#[derive(Debug, Clone)]
pub struct HiveOutcome {
    pub tiles: Vec<WorldTile>,
    pub gold_spent: i64,
    pub gold_remaining: i64,
    /// What buying the same tiles one by one would have cost on top.
    pub saved: i64,
}

#[derive(Debug, Clone)]
pub struct ClaimOutcome {
    pub tile: WorldTile,
    pub gold_spent: i64,
    pub gold_remaining: i64,
    pub distance_from_supply: i32,
}

#[derive(Debug, FromRow)]
struct SettlementRow {
    id: Uuid,
    world_id: Uuid,
    player_id: Uuid,
    tile_id: i64,
    name: String,
    level: i32,
    founded_at: DateTime<Utc>,
    q: i32,
    r: i32,
}

impl SettlementRow {
    fn into_model(self) -> Settlement {
        Settlement {
            id: SettlementId::from_uuid(self.id),
            world_id: WorldId::from_uuid(self.world_id),
            player_id: PlayerId::from_uuid(self.player_id),
            tile_id: self.tile_id,
            name: self.name,
            level: self.level,
            coord: AxialCoord::new(self.q, self.r),
            founded_at: self.founded_at,
        }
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

/// Is this a good place to found a capital: three rings of mostly open, dry land (plains, farmland, shore
/// meadow, no water or mountain), clear of props so there is room to build?
fn settleable(config: &tol_config::WorldConfig, coord: AxialCoord) -> bool {
    use tol_model::TerrainType::{CoastalLand, FertileLand, Plains};
    let disc = hex::spiral(coord, 3);
    let open = disc
        .iter()
        .filter(|c| {
            worldgen::generate_tile(config, **c)
                .is_some_and(|g| matches!(g.terrain, Plains | FertileLand | CoastalLand))
        })
        .count();
    open * 100 >= disc.len() * 70
        && disc
            .iter()
            .filter(|c| tol_core::props::tile_props(config, **c).len() > 1)
            .count()
            <= 6
}
