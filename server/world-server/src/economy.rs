//! Server-authoritative economy: lazy accrual, construction, and upgrades.
//!
//! Every command runs in one transaction that first *settles* the player:
//! it locks the player's resource rows, completes due queue items in
//! `completes_at` order (accruing up to each boundary so rate changes apply at
//! the right instant), then accrues up to the database clock. Lock order is
//! resources → settlement → queue → tiles, matching `claim_tile`.

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::json;
use sqlx::{FromRow, Postgres, Transaction};
use tol_config::{EconomyConfig, ResourceCost};
use tol_core::{
    economy::{self, Derived, OwnedBuilding, RESOURCE_COUNT, StockState},
    worldgen,
};
use tol_model::{
    AxialCoord, Building, BuildingId, BuildingKind, PlayerId, QueueItem, QueueItemId, QueueKind,
    ResourceKind, TerrainType,
};
use uuid::Uuid;

use crate::{EconomyError, WorldService};

#[derive(Debug, Clone)]
pub struct StockView {
    pub resource: ResourceKind,
    pub amount: i64,
    pub capacity: i64,
    pub production_per_hour: i64,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct EconomySnapshot {
    pub server_time: DateTime<Utc>,
    pub settlement_level: i32,
    pub max_settlement_level: i32,
    pub stocks: Vec<StockView>,
    pub population_cap: i64,
    pub population_used: i64,
    /// People living in the settlement; grows toward `population_cap`.
    pub population: i64,
    pub happiness: u8,
    pub production_multiplier_percent: i64,
    pub supply_bonus: i32,
    pub buildings: Vec<Building>,
    pub queue: Vec<QueueItem>,
    /// Set while a fallen capital's comeback bonuses are active.
    pub refuge_until: Option<DateTime<Utc>>,
    pub refuge_relocations: i32,
    /// Refunds waiting for storage room (see `resource_claims`).
    pub held: ResourceCost,
}

#[derive(Debug, Clone)]
pub struct CommandOutcome {
    pub item: QueueItem,
    pub snapshot: EconomySnapshot,
}

#[derive(Debug, Clone)]
pub struct CancelOutcome {
    pub item_id: QueueItemId,
    pub refunded: ResourceCost,
    pub snapshot: EconomySnapshot,
}

#[derive(Debug, Clone)]
pub struct CollectOutcome {
    pub gained: ResourceCost,
    pub snapshot: EconomySnapshot,
}

/// (id, terrain, owner, class, resource) of a tile a building is placed on.
type BuildTile = (i64, i16, Option<Uuid>, String, Option<i16>);

pub(crate) struct Settled {
    pub(crate) transaction: Transaction<'static, Postgres>,
    pub(crate) now: DateTime<Utc>,
    pub(crate) settlement_id: Uuid,
    pub(crate) settlement_tile_id: i64,
    pub(crate) level: i32,
    pub(crate) stocks: [StockState; RESOURCE_COUNT],
    pub(crate) buildings: Vec<Building>,
    pub(crate) gained: [i64; RESOURCE_COUNT],
    /// Food per hour eaten by the player's standing armies.
    pub(crate) upkeep: i64,
    pub(crate) refuge_until: Option<DateTime<Utc>>,
    pub(crate) refuge_relocations: i32,
    pub(crate) config: std::sync::Arc<EconomyConfig>,
    /// Production lost while a homeland occupation is in force.
    pub(crate) occupation_penalty: i64,
    /// People available to work (see `tol_core::economy::grow_population`).
    pub(crate) population: i64,
}

impl Settled {
    pub(crate) fn in_refuge(&self) -> bool {
        self.refuge_until.is_some_and(|until| until > self.now)
    }

    pub(crate) fn owned(&self) -> Vec<OwnedBuilding> {
        self.buildings
            .iter()
            .map(|building| owned_of(&self.config, building))
            .collect()
    }

    fn amounts(&self) -> [i64; RESOURCE_COUNT] {
        self.stocks.map(|stock| stock.amount)
    }
}

impl WorldService {
    /// Settle and return the player's economy. Accrual is automatic, so this
    /// is also the read path.
    pub async fn economy_snapshot(
        &self,
        player_id: PlayerId,
    ) -> Result<EconomySnapshot, EconomyError> {
        self.resolve_quietly().await;
        let mut settled = self.begin_settled(player_id).await?;
        let snapshot = self.snapshot_in(&mut settled, player_id).await?;
        settled.transaction.commit().await?;
        Ok(snapshot)
    }

    async fn held_in(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        player_id: PlayerId,
    ) -> Result<ResourceCost, EconomyError> {
        let rows: Vec<(i16, i64)> = sqlx::query_as(
            "SELECT resource, sum(amount)::bigint FROM resource_claims WHERE player_id = $1 \
             GROUP BY resource",
        )
        .bind(player_id.as_uuid())
        .fetch_all(&mut **tx)
        .await?;
        let mut held = ResourceCost::default();
        for (resource, amount) in rows {
            match ResourceKind::from_code(resource) {
                Some(ResourceKind::Food) => held.food = amount,
                Some(ResourceKind::Wood) => held.wood = amount,
                Some(ResourceKind::Stone) => held.stone = amount,
                Some(ResourceKind::Gold) => held.gold = amount,
                None => {}
            }
        }
        Ok(held)
    }

    /// Move refunds that were waiting for storage room into the stockpile, as
    /// far as there is room. Safe to call repeatedly or concurrently: claims
    /// are consumed under the player's resource lock, so none is paid twice.
    pub async fn collect_held(&self, player_id: PlayerId) -> Result<CollectOutcome, EconomyError> {
        let mut settled = self.begin_settled(player_id).await?;
        let claims: Vec<(i64, i16, i64)> = sqlx::query_as(
            "SELECT id, resource, amount FROM resource_claims WHERE player_id = $1 \
             ORDER BY id FOR UPDATE",
        )
        .bind(player_id.as_uuid())
        .fetch_all(&mut *settled.transaction)
        .await?;
        let mut moved = [0_i64; RESOURCE_COUNT];
        for (id, resource, amount) in claims {
            let Some(kind) = ResourceKind::from_code(resource) else {
                continue;
            };
            let stock = &mut settled.stocks[kind.index()];
            let take = amount.min((stock.capacity - stock.amount).max(0));
            if take == 0 {
                continue;
            }
            sqlx::query(
                "UPDATE player_resources SET amount = amount + $3 \
                 WHERE player_id = $1 AND resource = $2",
            )
            .bind(player_id.as_uuid())
            .bind(kind.code())
            .bind(take)
            .execute(&mut *settled.transaction)
            .await?;
            stock.amount += take;
            moved[kind.index()] += take;
            if take == amount {
                sqlx::query("DELETE FROM resource_claims WHERE id = $1")
                    .bind(id)
                    .execute(&mut *settled.transaction)
                    .await?;
            } else {
                sqlx::query("UPDATE resource_claims SET amount = amount - $2 WHERE id = $1")
                    .bind(id)
                    .bind(take)
                    .execute(&mut *settled.transaction)
                    .await?;
            }
        }
        let gained = ResourceCost {
            food: moved[ResourceKind::Food.index()],
            wood: moved[ResourceKind::Wood.index()],
            stone: moved[ResourceKind::Stone.index()],
            gold: moved[ResourceKind::Gold.index()],
        };
        if moved.iter().any(|value| *value > 0) {
            self.event(
                &mut settled.transaction,
                player_id,
                "economy.claims_collected",
                json!({ "moved": gained }),
            )
            .await?;
        }
        let snapshot = self.snapshot_in(&mut settled, player_id).await?;
        settled.transaction.commit().await?;
        Ok(CollectOutcome { gained, snapshot })
    }

    /// Explicit settle that audits any accrual it applied.
    pub async fn collect(&self, player_id: PlayerId) -> Result<CollectOutcome, EconomyError> {
        self.resolve_quietly().await;
        let mut settled = self.begin_settled(player_id).await?;
        let gained = ResourceCost {
            food: settled.gained[ResourceKind::Food.index()],
            wood: settled.gained[ResourceKind::Wood.index()],
            stone: settled.gained[ResourceKind::Stone.index()],
            gold: settled.gained[ResourceKind::Gold.index()],
        };
        if settled.gained.iter().any(|value| *value > 0) {
            let amounts = settled.amounts();
            self.event(
                &mut settled.transaction,
                player_id,
                "economy.collected",
                json!({
                    "gained": gained,
                    "amounts": amounts,
                }),
            )
            .await?;
        }
        let snapshot = self.snapshot_in(&mut settled, player_id).await?;
        settled.transaction.commit().await?;
        Ok(CollectOutcome { gained, snapshot })
    }

    pub async fn queue_build(
        &self,
        player_id: PlayerId,
        coord: AxialCoord,
        kind: BuildingKind,
    ) -> Result<CommandOutcome, EconomyError> {
        if !worldgen::contains(&self.config(), coord) {
            return Err(EconomyError::InvalidLocation);
        }
        let mut settled = self.begin_settled(player_id).await?;
        let pending = self
            .pending_items(&mut settled.transaction, player_id)
            .await?;
        let economy = self.economy();
        economy::check_queue(pending.len(), economy.builders(settled.level))?;

        let tile: Option<BuildTile> = sqlx::query_as(
            r#"
            SELECT id, terrain, owner_player_id, tile_class, resource
            FROM world_tiles
            WHERE world_id = $1 AND q = $2 AND r = $3
            FOR UPDATE
            "#,
        )
        .bind(self.record().id)
        .bind(coord.q)
        .bind(coord.r)
        .fetch_optional(&mut *settled.transaction)
        .await?;
        let (tile_id, terrain, owner, tile_class, tile_resource) =
            tile.ok_or(EconomyError::InvalidLocation)?;
        if owner != Some(player_id.as_uuid()) {
            return Err(EconomyError::TileNotOwned);
        }
        if kind == BuildingKind::Outpost {
            self.check_outpost(
                &mut settled,
                player_id,
                &pending,
                coord,
                &tile_class,
                tile_resource,
            )
            .await?;
        }
        let terrain = TerrainType::from_code(terrain).ok_or(EconomyError::InvalidLocation)?;
        if !terrain.is_claimable() {
            return Err(EconomyError::Water);
        }
        if tile_id == settled.settlement_tile_id {
            return Err(EconomyError::TileOccupied);
        }
        self.check_footprint(&mut settled, player_id, &pending, kind, coord, None)
            .await?;

        let def = economy
            .building_level(kind, 1)
            .ok_or(EconomyError::InvalidLocation)?;
        let derived = self.derived_for(&settled);
        economy::check_population(
            settled.population,
            derived.population_used + self.reserved_workers(&settled, &pending),
            def.workers,
        )?;

        let item_id = QueueItemId::new();
        let (cost, build_seconds) = self.refuge_terms(&settled, &def.cost, def.build_seconds);
        self.charge(&mut settled, player_id, &cost).await?;
        let (started_at, completes_at) = (settled.now, settled.now + seconds(build_seconds));
        let inserted = sqlx::query(
            r#"
            INSERT INTO construction_queue
                (id, world_id, player_id, settlement_id, kind, building_kind, tile_id,
                 target_level, cost, started_at, completes_at)
            VALUES ($1, $2, $3, $4, 'build', $5, $6, 1, $7, $8, $9)
            "#,
        )
        .bind(item_id.as_uuid())
        .bind(self.record().id)
        .bind(player_id.as_uuid())
        .bind(settled.settlement_id)
        .bind(kind.code())
        .bind(tile_id)
        .bind(json!(cost))
        .bind(started_at)
        .bind(completes_at)
        .execute(&mut *settled.transaction)
        .await;
        match inserted {
            Ok(_) => {}
            Err(error) if is_unique_violation(&error) => return Err(EconomyError::TileOccupied),
            Err(error) => return Err(error.into()),
        }

        self.event(
            &mut settled.transaction,
            player_id,
            "building.queued",
            json!({
                "item_id": item_id,
                "building": kind.name(),
                "q": coord.q,
                "r": coord.r,
                "cost": cost,
                "completes_at": completes_at,
            }),
        )
        .await?;

        let item = QueueItem {
            id: item_id,
            kind: QueueKind::Build,
            building_kind: Some(kind),
            building_id: None,
            coord: Some(coord),
            target_level: 1,
            started_at,
            completes_at,
        };
        self.finish(settled, player_id, item).await
    }

    /// The whole footprint must be the player's own buildable land with a gap to every other building
    /// (`tol_core::placement`).
    async fn check_footprint(
        &self,
        settled: &mut Settled,
        player_id: PlayerId,
        pending: &[(QueueItem, ResourceCost)],
        kind: BuildingKind,
        coord: AxialCoord,
        moving: Option<BuildingId>,
    ) -> Result<(), EconomyError> {
        use tol_core::placement::{self, Blocked, TileInfo};
        let footprint = placement::footprint(kind, coord);
        let mut tiles = std::collections::HashMap::new();
        for c in &footprint {
            let row: Option<(i16, Option<Uuid>)> = sqlx::query_as(
                "SELECT terrain, owner_player_id FROM world_tiles WHERE world_id = $1 AND q = $2 AND r = $3",
            )
            .bind(self.record().id)
            .bind(c.q)
            .bind(c.r)
            .fetch_optional(&mut *settled.transaction)
            .await?;
            if let Some((terrain, owner)) = row
                && let Some(terrain) = TerrainType::from_code(terrain)
            {
                tiles.insert(
                    (c.q, c.r),
                    TileInfo {
                        owned: owner == Some(player_id.as_uuid()),
                        terrain,
                    },
                );
            }
        }
        let home: (i32, i32) = sqlx::query_as("SELECT q, r FROM world_tiles WHERE id = $1")
            .bind(settled.settlement_tile_id)
            .fetch_one(&mut *settled.transaction)
            .await?;
        let mut others: Vec<(BuildingKind, AxialCoord)> = settled
            .buildings
            .iter()
            .filter(|b| Some(b.id) != moving)
            .map(|b| (b.kind, AxialCoord::new(b.q, b.r)))
            .collect();
        others.extend(pending.iter().filter_map(|(item, _)| {
            (item.kind == QueueKind::Build)
                .then(|| item.building_kind.zip(item.coord))
                .flatten()
        }));
        let result = placement::check(
            kind,
            coord,
            |c| tiles.get(&(c.q, c.r)).copied(),
            &others,
            AxialCoord::new(home.0, home.1),
        );
        match placement::first_block(&result) {
            None => Ok(()),
            Some(Blocked::NotOwned) => Err(EconomyError::TileNotOwned),
            Some(Blocked::Water) => Err(EconomyError::Water),
            Some(Blocked::Occupied) => Err(EconomyError::TileOccupied),
            Some(Blocked::Obstructed) => Err(EconomyError::Obstructed),
            Some(Blocked::TooClose) => Err(EconomyError::TooClose),
        }
    }

    /// Outposts are frontier extractors with real limits: they must sit on
    /// resource-bearing frontier land away from the capital, are capped per
    /// player (and per member by kingdom policy), and cost gold every hour.
    async fn check_outpost(
        &self,
        settled: &mut Settled,
        player_id: PlayerId,
        pending: &[(QueueItem, ResourceCost)],
        coord: AxialCoord,
        tile_class: &str,
        tile_resource: Option<i16>,
    ) -> Result<(), EconomyError> {
        let config = &self.economy().territory;
        if tile_class != "frontier" {
            return Err(EconomyError::OutpostNeedsFrontier);
        }
        if tile_resource.is_none() {
            return Err(EconomyError::OutpostNoResource);
        }
        let home: (i32, i32) = sqlx::query_as("SELECT q, r FROM world_tiles WHERE id = $1")
            .bind(settled.settlement_tile_id)
            .fetch_one(&mut *settled.transaction)
            .await?;
        if tol_core::hex::distance(coord, AxialCoord::new(home.0, home.1))
            < config.outpost_min_distance
        {
            return Err(EconomyError::OutpostTooClose);
        }
        let built = settled
            .buildings
            .iter()
            .filter(|building| building.kind == BuildingKind::Outpost)
            .count();
        let queued = pending
            .iter()
            .filter(|(item, _)| {
                item.building_kind == Some(BuildingKind::Outpost) && item.kind == QueueKind::Build
            })
            .count();
        let mut limit = config.max_outposts_per_player;
        if let Some(kingdom) =
            Self::kingdom_of(&mut settled.transaction, player_id.as_uuid()).await?
        {
            let allowed = self
                .active_policy(
                    &mut settled.transaction,
                    kingdom,
                    tol_core::policy::OUTPOSTS_PER_MEMBER,
                )
                .await?
                .as_i64()
                .unwrap_or(limit);
            limit = limit.min(allowed);
        }
        if i64::try_from(built + queued).unwrap_or(i64::MAX) >= limit {
            return Err(EconomyError::OutpostLimit);
        }
        Ok(())
    }

    /// Pick a finished building up and put it down on another tile of your land. It must obey the same placement
    /// rules as a new building (ownership, terrain, footprint, the gap to every other building), it cannot be in
    /// the middle of an upgrade, and outposts stay where their resource is.
    pub async fn move_building(
        &self,
        player_id: PlayerId,
        building_id: BuildingId,
        to: AxialCoord,
    ) -> Result<EconomySnapshot, EconomyError> {
        if !worldgen::contains(&self.config(), to) {
            return Err(EconomyError::InvalidLocation);
        }
        let mut settled = self.begin_settled(player_id).await?;
        let pending = self
            .pending_items(&mut settled.transaction, player_id)
            .await?;
        let building = settled
            .buildings
            .iter()
            .find(|building| building.id == building_id)
            .cloned()
            .ok_or(EconomyError::BuildingNotFound)?;
        if building.kind == BuildingKind::Outpost
            || pending
                .iter()
                .any(|(item, _)| item.building_id == Some(building_id))
        {
            return Err(EconomyError::AlreadyQueued);
        }
        let tile: Option<(i64, i16, Option<Uuid>)> = sqlx::query_as(
            "SELECT id, terrain, owner_player_id FROM world_tiles \
             WHERE world_id = $1 AND q = $2 AND r = $3 FOR UPDATE",
        )
        .bind(self.record().id)
        .bind(to.q)
        .bind(to.r)
        .fetch_optional(&mut *settled.transaction)
        .await?;
        let (tile_id, terrain, owner) = tile.ok_or(EconomyError::InvalidLocation)?;
        if owner != Some(player_id.as_uuid()) {
            return Err(EconomyError::TileNotOwned);
        }
        let terrain = TerrainType::from_code(terrain).ok_or(EconomyError::InvalidLocation)?;
        if !terrain.is_claimable() {
            return Err(EconomyError::Water);
        }
        if tile_id == settled.settlement_tile_id {
            return Err(EconomyError::TileOccupied);
        }
        self.check_footprint(
            &mut settled,
            player_id,
            &pending,
            building.kind,
            to,
            Some(building_id),
        )
        .await?;
        let moved = sqlx::query("UPDATE buildings SET tile_id = $2 WHERE id = $1")
            .bind(building_id.as_uuid())
            .bind(tile_id)
            .execute(&mut *settled.transaction)
            .await;
        match moved {
            Ok(_) => {}
            Err(error) if is_unique_violation(&error) => return Err(EconomyError::TileOccupied),
            Err(error) => return Err(error.into()),
        }
        self.event(
            &mut settled.transaction,
            player_id,
            "building.moved",
            json!({
                "building_id": building_id,
                "building": building.kind.name(),
                "from": { "q": building.q, "r": building.r },
                "to": { "q": to.q, "r": to.r },
            }),
        )
        .await?;
        // reload the building list so the snapshot shows the new place
        settled.buildings = load_buildings(&mut settled.transaction, player_id).await?;
        let snapshot = self.snapshot_in(&mut settled, player_id).await?;
        settled.transaction.commit().await?;
        Ok(snapshot)
    }

    pub async fn queue_upgrade_building(
        &self,
        player_id: PlayerId,
        building_id: BuildingId,
    ) -> Result<CommandOutcome, EconomyError> {
        let mut settled = self.begin_settled(player_id).await?;
        let pending = self
            .pending_items(&mut settled.transaction, player_id)
            .await?;
        let economy = self.economy();

        let building = settled
            .buildings
            .iter()
            .find(|building| building.id == building_id)
            .cloned()
            .ok_or(EconomyError::BuildingNotFound)?;
        let max_level = economy
            .building(building.kind)
            .map_or(1, tol_config::BuildingDef::max_level);
        economy::check_level_cap(building.level, max_level)?;
        if pending
            .iter()
            .any(|(item, _)| item.building_id == Some(building_id))
        {
            return Err(EconomyError::AlreadyQueued);
        }
        economy::check_queue(pending.len(), economy.builders(settled.level))?;

        let target = building.level + 1;
        let current_def = economy.building_level(building.kind, building.level);
        let def = economy
            .building_level(building.kind, target)
            .ok_or(EconomyError::Rejected(economy::EconomyRejection::MaxLevel))?;
        let extra_workers = (def.workers - current_def.map_or(0, |current| current.workers)).max(0);
        let derived = self.derived_for(&settled);
        economy::check_population(
            settled.population,
            derived.population_used + self.reserved_workers(&settled, &pending),
            extra_workers,
        )?;

        let item_id = QueueItemId::new();
        let (cost, build_seconds) = self.refuge_terms(&settled, &def.cost, def.build_seconds);
        self.charge(&mut settled, player_id, &cost).await?;
        let (started_at, completes_at) = (settled.now, settled.now + seconds(build_seconds));
        let inserted = sqlx::query(
            r#"
            INSERT INTO construction_queue
                (id, world_id, player_id, settlement_id, kind, building_kind, building_id,
                 tile_id, target_level, cost, started_at, completes_at)
            VALUES ($1, $2, $3, $4, 'upgrade_building', $5, $6, $7, $8, $9, $10, $11)
            "#,
        )
        .bind(item_id.as_uuid())
        .bind(self.record().id)
        .bind(player_id.as_uuid())
        .bind(settled.settlement_id)
        .bind(building.kind.code())
        .bind(building_id.as_uuid())
        .bind(building.tile_id)
        .bind(target)
        .bind(json!(cost))
        .bind(started_at)
        .bind(completes_at)
        .execute(&mut *settled.transaction)
        .await;
        match inserted {
            Ok(_) => {}
            Err(error) if is_unique_violation(&error) => return Err(EconomyError::AlreadyQueued),
            Err(error) => return Err(error.into()),
        }

        self.event(
            &mut settled.transaction,
            player_id,
            "building.upgrade_queued",
            json!({
                "item_id": item_id,
                "building_id": building_id,
                "building": building.kind.name(),
                "target_level": target,
                "cost": cost,
                "completes_at": completes_at,
            }),
        )
        .await?;

        let item = QueueItem {
            id: item_id,
            kind: QueueKind::UpgradeBuilding,
            building_kind: Some(building.kind),
            building_id: Some(building_id),
            coord: Some(AxialCoord::new(building.q, building.r)),
            target_level: target,
            started_at,
            completes_at,
        };
        self.finish(settled, player_id, item).await
    }

    /// Queue a repair of a damaged or ruined building. It takes a builder like
    /// any construction; the cost and time are a share of the building's
    /// current level (more for a ruin).
    pub async fn queue_repair(
        &self,
        player_id: PlayerId,
        building_id: BuildingId,
    ) -> Result<CommandOutcome, EconomyError> {
        let mut settled = self.begin_settled(player_id).await?;
        let pending = self
            .pending_items(&mut settled.transaction, player_id)
            .await?;
        let economy = self.economy();

        let building = settled
            .buildings
            .iter()
            .find(|building| building.id == building_id)
            .cloned()
            .ok_or(EconomyError::BuildingNotFound)?;
        if !building.damaged {
            return Err(EconomyError::NotDamaged);
        }
        if pending
            .iter()
            .any(|(item, _)| item.building_id == Some(building_id))
        {
            return Err(EconomyError::AlreadyQueued);
        }
        economy::check_queue(pending.len(), economy.builders(settled.level))?;

        let def = economy
            .building_level(building.kind, building.level)
            .ok_or(EconomyError::BuildingNotFound)?;
        let percent = if building.ruined {
            economy.territory.ruined_repair_cost_percent
        } else {
            economy.territory.repair_cost_percent
        };
        let (cost, build_seconds) = self.refuge_terms(
            &settled,
            &def.cost.scaled(percent, 100),
            (def.build_seconds * percent / 100).max(1),
        );
        self.charge(&mut settled, player_id, &cost).await?;
        let item_id = QueueItemId::new();
        let (started_at, completes_at) = (settled.now, settled.now + seconds(build_seconds));
        let inserted = sqlx::query(
            r#"
            INSERT INTO construction_queue
                (id, world_id, player_id, settlement_id, kind, building_kind, building_id,
                 tile_id, target_level, cost, started_at, completes_at)
            VALUES ($1, $2, $3, $4, 'repair', $5, $6, $7, $8, $9, $10, $11)
            "#,
        )
        .bind(item_id.as_uuid())
        .bind(self.record().id)
        .bind(player_id.as_uuid())
        .bind(settled.settlement_id)
        .bind(building.kind.code())
        .bind(building_id.as_uuid())
        .bind(building.tile_id)
        .bind(building.level)
        .bind(json!(cost))
        .bind(started_at)
        .bind(completes_at)
        .execute(&mut *settled.transaction)
        .await;
        match inserted {
            Ok(_) => {}
            Err(error) if is_unique_violation(&error) => return Err(EconomyError::AlreadyQueued),
            Err(error) => return Err(error.into()),
        }

        self.event(
            &mut settled.transaction,
            player_id,
            "building.repair_queued",
            json!({
                "item_id": item_id,
                "building_id": building_id,
                "building": building.kind.name(),
                "ruined": building.ruined,
                "cost": cost,
                "completes_at": completes_at,
            }),
        )
        .await?;

        let item = QueueItem {
            id: item_id,
            kind: QueueKind::Repair,
            building_kind: Some(building.kind),
            building_id: Some(building_id),
            coord: Some(AxialCoord::new(building.q, building.r)),
            target_level: building.level,
            started_at,
            completes_at,
        };
        self.finish(settled, player_id, item).await
    }

    /// Settle every player who has a building due to fall into ruin.
    pub async fn ruin_neglected_for_all(&self, limit: i64) -> Result<usize, EconomyError> {
        let before = self.now() - TimeDelta::hours(self.economy().territory.ruin_after_hours);
        let players: Vec<(Uuid,)> = sqlx::query_as(
            "SELECT DISTINCT player_id FROM buildings WHERE world_id = $1 \
             AND condition = 'damaged' AND damaged_since <= $2 LIMIT $3",
        )
        .bind(self.record().id)
        .bind(before)
        .bind(limit)
        .fetch_all(self.pool())
        .await?;
        let mut settled_players = 0;
        for (player,) in players {
            match self.economy_snapshot(PlayerId::from_uuid(player)).await {
                Ok(_) => settled_players += 1,
                Err(EconomyError::SettlementNotFound) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(settled_players)
    }

    pub async fn queue_upgrade_settlement(
        &self,
        player_id: PlayerId,
    ) -> Result<CommandOutcome, EconomyError> {
        let mut settled = self.begin_settled(player_id).await?;
        let pending = self
            .pending_items(&mut settled.transaction, player_id)
            .await?;
        let economy = self.economy();

        economy::check_level_cap(settled.level, economy.max_settlement_level())?;
        if pending
            .iter()
            .any(|(item, _)| item.kind == QueueKind::UpgradeSettlement)
        {
            return Err(EconomyError::AlreadyQueued);
        }
        economy::check_queue(pending.len(), economy.builders(settled.level))?;

        let target = settled.level + 1;
        let def = economy
            .settlement_level(target)
            .ok_or(EconomyError::Rejected(economy::EconomyRejection::MaxLevel))?;
        economy::check_buildings_required(settled.buildings.len(), def.required_buildings)?;

        let item_id = QueueItemId::new();
        let (cost, build_seconds) = self.refuge_terms(&settled, &def.cost, def.build_seconds);
        self.charge(&mut settled, player_id, &cost).await?;
        let (started_at, completes_at) = (settled.now, settled.now + seconds(build_seconds));
        let inserted = sqlx::query(
            r#"
            INSERT INTO construction_queue
                (id, world_id, player_id, settlement_id, kind, target_level, cost,
                 started_at, completes_at)
            VALUES ($1, $2, $3, $4, 'upgrade_settlement', $5, $6, $7, $8)
            "#,
        )
        .bind(item_id.as_uuid())
        .bind(self.record().id)
        .bind(player_id.as_uuid())
        .bind(settled.settlement_id)
        .bind(target)
        .bind(json!(cost))
        .bind(started_at)
        .bind(completes_at)
        .execute(&mut *settled.transaction)
        .await;
        match inserted {
            Ok(_) => {}
            Err(error) if is_unique_violation(&error) => return Err(EconomyError::AlreadyQueued),
            Err(error) => return Err(error.into()),
        }

        self.event(
            &mut settled.transaction,
            player_id,
            "settlement.upgrade_queued",
            json!({
                "item_id": item_id,
                "target_level": target,
                "cost": cost,
                "completes_at": completes_at,
            }),
        )
        .await?;

        let item = QueueItem {
            id: item_id,
            kind: QueueKind::UpgradeSettlement,
            building_kind: None,
            building_id: None,
            coord: None,
            target_level: target,
            started_at,
            completes_at,
        };
        self.finish(settled, player_id, item).await
    }

    /// Cancel a pending item and refund a configured share of its cost.
    pub async fn cancel_construction(
        &self,
        player_id: PlayerId,
        item_id: QueueItemId,
    ) -> Result<CancelOutcome, EconomyError> {
        let mut settled = self.begin_settled(player_id).await?;
        let pending = self
            .pending_items(&mut settled.transaction, player_id)
            .await?;

        let Some((item, cost)) = pending.into_iter().find(|(item, _)| item.id == item_id) else {
            let existing: Option<(String,)> = sqlx::query_as(
                "SELECT status FROM construction_queue WHERE id = $1 AND player_id = $2",
            )
            .bind(item_id.as_uuid())
            .bind(player_id.as_uuid())
            .fetch_optional(&mut *settled.transaction)
            .await?;
            return Err(if existing.is_some() {
                EconomyError::QueueItemNotCancellable
            } else {
                EconomyError::QueueItemNotFound
            });
        };

        let refunded = economy::refund(&cost, self.economy().cancel_refund_percent);
        for kind in ResourceKind::ALL {
            let amount = refunded.get(kind);
            let (new_amount,): (i64,) = sqlx::query_as(
                r#"
                UPDATE player_resources
                SET amount = GREATEST(amount, LEAST(capacity, amount + $3))
                WHERE player_id = $1 AND resource = $2
                RETURNING amount
                "#,
            )
            .bind(player_id.as_uuid())
            .bind(kind.code())
            .bind(amount)
            .fetch_one(&mut *settled.transaction)
            .await?;
            settled.stocks[kind.index()].amount = new_amount;
        }

        let updated = sqlx::query(
            r#"
            UPDATE construction_queue
            SET status = 'cancelled', finished_at = $2
            WHERE id = $1 AND status = 'pending'
            "#,
        )
        .bind(item_id.as_uuid())
        .bind(settled.now)
        .execute(&mut *settled.transaction)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(EconomyError::QueueItemNotCancellable);
        }

        self.event(
            &mut settled.transaction,
            player_id,
            "construction.cancelled",
            json!({
                "item_id": item_id,
                "kind": item.kind.as_str(),
                "refunded": refunded,
            }),
        )
        .await?;

        let snapshot = self.snapshot_in(&mut settled, player_id).await?;
        settled.transaction.commit().await?;
        Ok(CancelOutcome {
            item_id,
            refunded,
            snapshot,
        })
    }

    /// Superseded: a homeland is fixed and can never be taken, so there is
    /// nothing to flee from. Kept so existing clients get a stable answer.
    pub async fn relocate_settlement(
        &self,
        _player_id: PlayerId,
        _coord: AxialCoord,
    ) -> Result<EconomySnapshot, EconomyError> {
        Err(EconomyError::HomelandFixed)
    }

    /// Remove a completed building, refunding a share of everything spent on
    /// it. Storage may shrink below the current amount; the overflow is kept
    /// but nothing more accrues until stock falls under capacity.
    pub async fn demolish_building(
        &self,
        player_id: PlayerId,
        building_id: BuildingId,
    ) -> Result<CancelOutcome, EconomyError> {
        let mut settled = self.begin_settled(player_id).await?;
        let pending = self
            .pending_items(&mut settled.transaction, player_id)
            .await?;
        let economy = self.economy();

        let building = settled
            .buildings
            .iter()
            .find(|building| building.id == building_id)
            .cloned()
            .ok_or(EconomyError::BuildingNotFound)?;
        if pending
            .iter()
            .any(|(item, _)| item.building_id == Some(building_id))
        {
            return Err(EconomyError::BuildingBusy);
        }

        let mut spent = ResourceCost::default();
        for level in 1..=building.level {
            if let Some(def) = economy.building_level(building.kind, level) {
                spent.food += def.cost.food;
                spent.wood += def.cost.wood;
                spent.stone += def.cost.stone;
                spent.gold += def.cost.gold;
            }
        }
        let refunded = economy::refund(&spent, economy.cancel_refund_percent);

        let deleted = sqlx::query("DELETE FROM buildings WHERE id = $1 AND player_id = $2")
            .bind(building_id.as_uuid())
            .bind(player_id.as_uuid())
            .execute(&mut *settled.transaction)
            .await?;
        if deleted.rows_affected() != 1 {
            return Err(EconomyError::BuildingNotFound);
        }
        settled
            .buildings
            .retain(|building| building.id != building_id);

        let derived = self.derived_for(&settled);
        let now = settled.now;
        economy::advance(&mut settled.stocks, &derived, now);
        for kind in ResourceKind::ALL {
            let stock = &mut settled.stocks[kind.index()];
            let room = (stock.capacity - stock.amount).max(0);
            stock.amount += refunded.get(kind).min(room);
        }
        persist_stocks(&mut settled.transaction, player_id, &settled.stocks).await?;

        self.event(
            &mut settled.transaction,
            player_id,
            "building.demolished",
            json!({
                "building_id": building_id,
                "building": building.kind.name(),
                "level": building.level,
                "q": building.q,
                "r": building.r,
                "refunded": refunded,
            }),
        )
        .await?;

        let snapshot = self.snapshot_in(&mut settled, player_id).await?;
        settled.transaction.commit().await?;
        Ok(CancelOutcome {
            item_id: QueueItemId::from_uuid(building_id.as_uuid()),
            refunded,
            snapshot,
        })
    }

    /// Complete due construction for every player that has some. Idempotent
    /// and safe to run concurrently with API traffic.
    pub async fn complete_due_for_all(&self, limit: i64) -> Result<usize, EconomyError> {
        let players: Vec<(Uuid,)> = sqlx::query_as(
            r#"
            SELECT DISTINCT player_id
            FROM construction_queue
            WHERE world_id = $1 AND status = 'pending' AND completes_at <= now()
            LIMIT $2
            "#,
        )
        .bind(self.record().id)
        .bind(limit)
        .fetch_all(self.pool())
        .await?;

        let mut settled_players = 0;
        for (player,) in players {
            match self.economy_snapshot(PlayerId::from_uuid(player)).await {
                Ok(_) => settled_players += 1,
                Err(EconomyError::SettlementNotFound) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(settled_players)
    }

    /// Lock, complete due items, and accrue to the server clock.
    pub(crate) async fn begin_settled(&self, player_id: PlayerId) -> Result<Settled, EconomyError> {
        self.begin_settled_at(player_id, self.now()).await
    }

    /// Like [`Self::begin_settled`] but settles to `at`, so a battle can be
    /// resolved against the economy exactly as it stood at the arrival time.
    pub(crate) async fn begin_settled_at(
        &self,
        player_id: PlayerId,
        at: DateTime<Utc>,
    ) -> Result<Settled, EconomyError> {
        let economy = self.economy();
        let mut transaction = self.pool().begin().await?;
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
            .bind(self.record().id)
            .bind(kind.code())
            .bind(stock.amount)
            .bind(stock.capacity)
            .bind(stock.production_per_hour)
            .execute(&mut *transaction)
            .await?;
        }

        let rows = sqlx::query_as::<_, StockRow>(
            r#"
            SELECT resource, amount, capacity, production_per_hour, accrual_remainder, updated_at,
                   starving_since
            FROM player_resources
            WHERE player_id = $1
            ORDER BY resource
            FOR UPDATE
            "#,
        )
        .bind(player_id.as_uuid())
        .fetch_all(&mut *transaction)
        .await?;
        let now = at;
        let mut starving: Option<DateTime<Utc>> = None;
        let mut states = Vec::with_capacity(RESOURCE_COUNT);
        for row in rows {
            if row.resource == ResourceKind::Food.code() {
                starving = row.starving_since;
            }
            if usize::try_from(row.resource).ok() != Some(states.len()) {
                return Err(EconomyError::Corrupt("unexpected resource rows"));
            }
            states.push(StockState {
                amount: row.amount,
                capacity: row.capacity,
                rate: row.production_per_hour,
                remainder: row.accrual_remainder,
                updated_at: row.updated_at,
            });
        }
        let mut stocks: [StockState; RESOURCE_COUNT] = states
            .try_into()
            .map_err(|_| EconomyError::Corrupt("missing resource rows"))?;
        let before = stocks.map(|stock| stock.amount);
        let population_since = stocks[0].updated_at;

        let settlement: Option<(Uuid, i64, i32, Option<i64>, i64)> = sqlx::query_as(
            "SELECT id, tile_id, level, population, population_remainder \
             FROM settlements WHERE player_id = $1 FOR UPDATE",
        )
        .bind(player_id.as_uuid())
        .fetch_optional(&mut *transaction)
        .await?;
        let (settlement_id, settlement_tile_id, mut level, stored_population, population_remainder) =
            settlement.ok_or(EconomyError::SettlementNotFound)?;

        // A building left damaged too long falls into ruin.
        let ruin_before = now - TimeDelta::hours(economy.territory.ruin_after_hours);
        let ruined: Vec<(Uuid, i16)> = sqlx::query_as(
            "UPDATE buildings SET condition = 'ruined' WHERE player_id = $1 \
             AND condition = 'damaged' AND damaged_since <= $2 RETURNING id, kind",
        )
        .bind(player_id.as_uuid())
        .bind(ruin_before)
        .fetch_all(&mut *transaction)
        .await?;
        for (id, kind) in ruined {
            self.event(
                &mut transaction,
                player_id,
                "building.ruined",
                json!({
                    "building_id": id,
                    "building": BuildingKind::from_code(kind).map(BuildingKind::name),
                }),
            )
            .await?;
        }

        let mut buildings = load_buildings(&mut transaction, player_id).await?;
        let (refuge_until, refuge_relocations): (Option<DateTime<Utc>>, i32) =
            sqlx::query_as("SELECT refuge_until, refuge_relocations FROM players WHERE id = $1")
                .bind(player_id.as_uuid())
                .fetch_one(&mut *transaction)
                .await?;
        let (occupied,): (bool,) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM sieges WHERE defender_player_id = $1 \
             AND target_kind = 'homeland' AND status = 'occupied')",
        )
        .bind(player_id.as_uuid())
        .fetch_one(&mut *transaction)
        .await?;
        let occupation_penalty = if occupied {
            economy.territory.homeland_production_penalty_percent
        } else {
            0
        };
        let mut upkeep = {
            let (spearmen, archers, cavalry): (i64, i64, i64) = sqlx::query_as(
                "SELECT COALESCE(SUM(spearmen), 0)::BIGINT, COALESCE(SUM(archers), 0)::BIGINT, \
                 COALESCE(SUM(cavalry), 0)::BIGINT FROM armies WHERE player_id = $1",
            )
            .bind(player_id.as_uuid())
            .fetch_one(&mut *transaction)
            .await?;
            let clamp = |value: i64| i32::try_from(value).unwrap_or(i32::MAX);
            economy::army_upkeep(
                &economy.military,
                &tol_model::Troops::new(clamp(spearmen), clamp(archers), clamp(cavalry)),
            )
        };

        let due = sqlx::query_as::<_, QueueRow>(QUEUE_SELECT_DUE)
            .bind(player_id.as_uuid())
            .bind(now)
            .fetch_all(&mut *transaction)
            .await?;
        for row in due {
            let item = row.into_item()?;
            let owned: Vec<OwnedBuilding> = buildings
                .iter()
                .map(|building| owned_of(economy, building))
                .collect();
            advance_refuge(
                economy,
                level,
                &owned,
                upkeep,
                refuge_until,
                occupation_penalty,
                &mut stocks,
                &mut starving,
                item.completes_at,
            );

            match item.kind {
                QueueKind::Build => {
                    let kind = item
                        .building_kind
                        .ok_or(EconomyError::Corrupt("build item without kind"))?;
                    let coord = item
                        .coord
                        .ok_or(EconomyError::Corrupt("build item without tile"))?;
                    let building_id = BuildingId::new();
                    let (tile_id, created_at, tile_resource, richness): (
                        i64,
                        DateTime<Utc>,
                        Option<i16>,
                        i16,
                    ) = sqlx::query_as(
                        r#"
                        WITH tile AS (
                            SELECT id FROM world_tiles
                            WHERE world_id = $2 AND q = $3 AND r = $4
                        )
                        INSERT INTO buildings
                            (id, world_id, player_id, settlement_id, tile_id, kind, level,
                             builder_player_id, culture)
                        SELECT $1, $2, $5, $6, tile.id, $7, $8, $5,
                               (SELECT civilization FROM players WHERE id = $5)
                        FROM tile
                        RETURNING tile_id, created_at,
                            (SELECT resource FROM world_tiles WHERE id = tile_id),
                            (SELECT richness FROM world_tiles WHERE id = tile_id)
                        "#,
                    )
                    .bind(building_id.as_uuid())
                    .bind(self.record().id)
                    .bind(coord.q)
                    .bind(coord.r)
                    .bind(player_id.as_uuid())
                    .bind(settlement_id)
                    .bind(kind.code())
                    .bind(item.target_level)
                    .fetch_one(&mut *transaction)
                    .await?;
                    let tile_resource = tile_resource.and_then(ResourceKind::from_code);
                    let richness = u8::try_from(richness).unwrap_or(0);
                    buildings.push(Building {
                        id: building_id,
                        player_id,
                        tile_id,
                        q: coord.q,
                        r: coord.r,
                        kind,
                        level: item.target_level,
                        created_at,
                        builder_player_id: Some(player_id),
                        culture: None,
                        damaged: false,
                        ruined: false,
                        captured_from: None,
                        captured_at: None,
                        tile_resource,
                        richness,
                    });
                }
                QueueKind::UpgradeBuilding => {
                    let building_id = item
                        .building_id
                        .ok_or(EconomyError::Corrupt("upgrade item without building"))?;
                    sqlx::query("UPDATE buildings SET level = $2 WHERE id = $1 AND level < $2")
                        .bind(building_id.as_uuid())
                        .bind(item.target_level)
                        .execute(&mut *transaction)
                        .await?;
                    if let Some(building) = buildings
                        .iter_mut()
                        .find(|building| building.id == building_id)
                    {
                        building.level = item.target_level;
                    }
                }
                QueueKind::Repair => {
                    let building_id = item
                        .building_id
                        .ok_or(EconomyError::Corrupt("repair item without building"))?;
                    sqlx::query(
                        "UPDATE buildings SET condition = 'intact', damaged_since = NULL \
                         WHERE id = $1",
                    )
                    .bind(building_id.as_uuid())
                    .execute(&mut *transaction)
                    .await?;
                    if let Some(building) = buildings
                        .iter_mut()
                        .find(|building| building.id == building_id)
                    {
                        building.damaged = false;
                        building.ruined = false;
                    }
                }
                QueueKind::UpgradeSettlement => {
                    sqlx::query("UPDATE settlements SET level = $2 WHERE id = $1 AND level < $2")
                        .bind(settlement_id)
                        .bind(item.target_level)
                        .execute(&mut *transaction)
                        .await?;
                    level = item.target_level;
                }
            }

            sqlx::query(
                "UPDATE construction_queue SET status = 'completed', finished_at = $2 \
                 WHERE id = $1 AND status = 'pending'",
            )
            .bind(item.id.as_uuid())
            .bind(now)
            .execute(&mut *transaction)
            .await?;

            let event_type = match item.kind {
                QueueKind::UpgradeSettlement => "settlement.upgraded",
                QueueKind::Repair => "building.repaired",
                _ => "building.completed",
            };
            self.event(
                &mut transaction,
                player_id,
                event_type,
                json!({
                    "item_id": item.id,
                    "kind": item.kind.as_str(),
                    "building": item.building_kind.map(BuildingKind::name),
                    "level": item.target_level,
                    "completed_at": item.completes_at,
                }),
            )
            .await?;
        }

        let owned: Vec<OwnedBuilding> = buildings
            .iter()
            .map(|building| owned_of(economy, building))
            .collect();
        // Finished training batches become armies; their upkeep starts when each one finishes.
        let trained: Vec<(DateTime<Utc>,)> = sqlx::query_as(
            "SELECT DISTINCT completes_at FROM training_queue \
             WHERE player_id = $1 AND completes_at <= $2 ORDER BY completes_at",
        )
        .bind(player_id.as_uuid())
        .bind(now)
        .fetch_all(&mut *transaction)
        .await?;
        for (at,) in trained {
            let at = at.max(stocks[0].updated_at);
            advance_refuge(
                economy,
                level,
                &owned,
                upkeep,
                refuge_until,
                occupation_penalty,
                &mut stocks,
                &mut starving,
                at,
            );
            upkeep += self
                .complete_training_in(&mut transaction, player_id, at)
                .await?;
        }
        let military = &economy.military;
        let interval = TimeDelta::seconds(military.desertion_interval_seconds);
        for _ in 0..1_000 {
            let bonus = refuge_bonus(economy, refuge_until, stocks[0].updated_at);
            let derived =
                economy::derive(economy, level, &owned, upkeep, bonus - occupation_penalty);
            let food = stocks[ResourceKind::Food.index()];
            if starving.is_none()
                && food.amount == 0
                && derived.rates[ResourceKind::Food.index()] < 0
            {
                starving = Some(food.updated_at);
            }
            let boundary = starving
                .map(|since| since + interval)
                .filter(|at| *at <= now);
            advance_refuge(
                economy,
                level,
                &owned,
                upkeep,
                refuge_until,
                occupation_penalty,
                &mut stocks,
                &mut starving,
                boundary.unwrap_or(now),
            );
            match boundary {
                None => break,
                Some(at) if starving.is_some() => {
                    upkeep -= self
                        .desert(&mut transaction, player_id, military.desertion_percent, at)
                        .await?;
                    upkeep = upkeep.max(0);
                    starving = Some(at);
                }
                Some(_) => {}
            }
        }

        let tribute = self
            .apply_tribute(
                &mut transaction,
                player_id.as_uuid(),
                &before,
                &mut stocks,
                now,
            )
            .await?;

        persist_stocks(&mut transaction, player_id, &stocks).await?;

        // Population grows toward the housing cap (an untracked settlement starts full).
        let final_derived = economy::derive(
            economy,
            level,
            &buildings
                .iter()
                .map(|building| owned_of(economy, building))
                .collect::<Vec<_>>(),
            upkeep,
            refuge_bonus(economy, refuge_until, now) - occupation_penalty,
        );
        let (population, population_remainder) = match stored_population {
            None => (final_derived.population_cap, 0),
            Some(stored) => economy::grow_population(
                economy,
                stored,
                population_remainder,
                final_derived.population_cap,
                final_derived.rates[ResourceKind::Food.index()],
                starving.is_some(),
                (now - population_since).num_seconds(),
            ),
        };
        sqlx::query(
            "UPDATE settlements SET population = $2, population_remainder = $3 WHERE id = $1",
        )
        .bind(settlement_id)
        .bind(population)
        .bind(population_remainder)
        .execute(&mut *transaction)
        .await?;

        sqlx::query(
            "UPDATE player_resources SET starving_since = $2 \
             WHERE player_id = $1 AND resource = $3",
        )
        .bind(player_id.as_uuid())
        .bind(starving)
        .bind(ResourceKind::Food.code())
        .execute(&mut *transaction)
        .await?;

        let mut gained = [0_i64; RESOURCE_COUNT];
        for (index, value) in gained.iter_mut().enumerate() {
            *value = (stocks[index].amount - before[index]).max(0);
        }
        let _ = tribute;
        if self
            .deliver_tribute(&mut transaction, player_id.as_uuid())
            .await?
        {
            let rows: Vec<(i16, i64)> = sqlx::query_as(
                "SELECT resource, amount FROM player_resources WHERE player_id = $1",
            )
            .bind(player_id.as_uuid())
            .fetch_all(&mut *transaction)
            .await?;
            for (resource, amount) in rows {
                if let Some(kind) = ResourceKind::from_code(resource) {
                    stocks[kind.index()].amount = amount;
                }
            }
        }

        Ok(Settled {
            transaction,
            now,
            settlement_id,
            settlement_tile_id,
            level,
            stocks,
            buildings,
            gained,
            upkeep,
            refuge_until,
            refuge_relocations,
            config: self.economy_arc(),
            occupation_penalty,
            population,
        })
    }

    /// One round of desertion across all of the player's armies. Returns the
    /// food upkeep the deserters no longer cost.
    async fn desert(
        &self,
        transaction: &mut Transaction<'static, Postgres>,
        player_id: PlayerId,
        percent: i64,
        at: DateTime<Utc>,
    ) -> Result<i64, EconomyError> {
        let rows: Vec<(Uuid, i32, i32, i32)> = sqlx::query_as(
            "SELECT id, spearmen, archers, cavalry FROM armies WHERE player_id = $1 \
             ORDER BY id FOR UPDATE",
        )
        .bind(player_id.as_uuid())
        .fetch_all(&mut **transaction)
        .await?;

        let military = &self.economy().military;
        let mut total = tol_model::Troops::default();
        for (id, spearmen, archers, cavalry) in rows {
            let troops = tol_model::Troops::new(spearmen, archers, cavalry);
            let lost = economy::desertion_losses(&troops, percent);
            if lost.is_empty() {
                continue;
            }
            total = total.plus(&lost);
            let left = troops.minus(&lost);
            if left.is_empty() {
                sqlx::query("DELETE FROM armies WHERE id = $1")
                    .bind(id)
                    .execute(&mut **transaction)
                    .await?;
            } else {
                sqlx::query(
                    "UPDATE armies SET spearmen = $2, archers = $3, cavalry = $4 WHERE id = $1",
                )
                .bind(id)
                .bind(left.spearmen)
                .bind(left.archers)
                .bind(left.cavalry)
                .execute(&mut **transaction)
                .await?;
            }
        }
        if !total.is_empty() {
            self.event(
                transaction,
                player_id,
                "army.deserted",
                json!({ "deserters": total, "reason": "starvation", "at": at }),
            )
            .await?;
        }
        Ok(economy::army_upkeep(military, &total))
    }

    /// Settle at the start of a claim so gold production is current. Returns
    /// the open transaction and the settlement's level.
    pub(crate) async fn begin_settled_for_claim(
        &self,
        player_id: PlayerId,
    ) -> Result<(Transaction<'static, Postgres>, i32, bool), EconomyError> {
        let settled = self.begin_settled(player_id).await?;
        let refuge = settled.in_refuge();
        Ok((settled.transaction, settled.level, refuge))
    }

    /// Recompute stored rates and capacity after troops or buildings changed
    /// inside an open settled transaction.
    pub(crate) async fn refresh_rates(
        &self,
        settled: &mut Settled,
        player_id: PlayerId,
    ) -> Result<(), EconomyError> {
        let derived = self.derived_for(settled);
        let now = settled.now;
        economy::advance(&mut settled.stocks, &derived, now);
        persist_stocks(&mut settled.transaction, player_id, &settled.stocks).await
    }

    /// Construction cost and time after any refuge discount.
    pub(crate) fn refuge_terms(
        &self,
        settled: &Settled,
        cost: &ResourceCost,
        seconds: i64,
    ) -> (ResourceCost, i64) {
        if !settled.in_refuge() {
            return (*cost, seconds);
        }
        let keep = 100 - self.economy().refuge.discount_percent;
        (cost.scaled(keep, 100), (seconds * keep / 100).max(1))
    }

    pub(crate) fn derived_for(&self, settled: &Settled) -> Derived {
        economy::derive(
            self.economy(),
            settled.level,
            &settled.owned(),
            settled.upkeep,
            (if settled.in_refuge() {
                self.economy().refuge.production_bonus_percent
            } else {
                0
            }) - settled.occupation_penalty,
        )
    }

    fn reserved_workers(&self, _settled: &Settled, pending: &[(QueueItem, ResourceCost)]) -> i64 {
        let economy = self.economy();
        pending
            .iter()
            .map(|(item, _)| match (item.kind, item.building_kind) {
                (QueueKind::Build, Some(kind)) => {
                    economy.building_level(kind, 1).map_or(0, |def| def.workers)
                }
                (QueueKind::UpgradeBuilding, Some(kind)) => {
                    let next = economy.building_level(kind, item.target_level);
                    let current = economy.building_level(kind, item.target_level - 1);
                    (next.map_or(0, |def| def.workers) - current.map_or(0, |def| def.workers))
                        .max(0)
                }
                _ => 0,
            })
            .sum()
    }

    pub(crate) async fn charge(
        &self,
        settled: &mut Settled,
        player_id: PlayerId,
        cost: &ResourceCost,
    ) -> Result<(), EconomyError> {
        economy::check_cost(&settled.amounts(), cost)?;
        for kind in ResourceKind::ALL {
            let amount = cost.get(kind);
            if amount == 0 {
                continue;
            }
            let remaining: Option<(i64,)> = sqlx::query_as(
                r#"
                UPDATE player_resources
                SET amount = amount - $3
                WHERE player_id = $1 AND resource = $2 AND amount >= $3
                RETURNING amount
                "#,
            )
            .bind(player_id.as_uuid())
            .bind(kind.code())
            .bind(amount)
            .fetch_optional(&mut *settled.transaction)
            .await?;
            let (remaining,) = remaining.ok_or(EconomyError::Rejected(
                economy::EconomyRejection::InsufficientResources,
            ))?;
            settled.stocks[kind.index()].amount = remaining;
        }
        Ok(())
    }

    pub(crate) async fn event(
        &self,
        transaction: &mut Transaction<'static, Postgres>,
        player_id: PlayerId,
        event_type: &str,
        payload: serde_json::Value,
    ) -> Result<(), EconomyError> {
        sqlx::query(
            "INSERT INTO game_events (world_id, player_id, event_type, payload) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(self.record().id)
        .bind(player_id.as_uuid())
        .bind(event_type)
        .bind(payload)
        .execute(&mut **transaction)
        .await?;
        Ok(())
    }

    pub(crate) async fn pending_items(
        &self,
        transaction: &mut Transaction<'static, Postgres>,
        player_id: PlayerId,
    ) -> Result<Vec<(QueueItem, ResourceCost)>, EconomyError> {
        let rows = sqlx::query_as::<_, QueueRow>(QUEUE_SELECT_PENDING)
            .bind(player_id.as_uuid())
            .fetch_all(&mut **transaction)
            .await?;
        rows.into_iter()
            .map(|row| {
                let cost = serde_json::from_value(row.cost.clone())
                    .map_err(|_| EconomyError::Corrupt("invalid stored cost"))?;
                Ok((row.into_item()?, cost))
            })
            .collect()
    }

    pub(crate) async fn snapshot_in(
        &self,
        settled: &mut Settled,
        player_id: PlayerId,
    ) -> Result<EconomySnapshot, EconomyError> {
        let queue = self
            .pending_items(&mut settled.transaction, player_id)
            .await?
            .into_iter()
            .map(|(item, _)| item)
            .collect();
        let derived = self.derived_for(settled);
        let stocks = ResourceKind::ALL
            .iter()
            .map(|kind| {
                let stock = &settled.stocks[kind.index()];
                StockView {
                    resource: *kind,
                    amount: stock.amount,
                    capacity: stock.capacity,
                    production_per_hour: stock.rate,
                    updated_at: stock.updated_at,
                }
            })
            .collect();
        Ok(EconomySnapshot {
            server_time: settled.now,
            settlement_level: settled.level,
            max_settlement_level: self.economy().max_settlement_level(),
            stocks,
            population_cap: derived.population_cap,
            population_used: derived.population_used,
            population: settled.population,
            happiness: derived.happiness,
            production_multiplier_percent: derived.multiplier_percent,
            supply_bonus: derived.supply_bonus,
            buildings: settled.buildings.clone(),
            queue,
            refuge_until: settled.refuge_until.filter(|until| *until > settled.now),
            refuge_relocations: if settled.in_refuge() {
                settled.refuge_relocations
            } else {
                0
            },
            held: self.held_in(&mut settled.transaction, player_id).await?,
        })
    }

    async fn finish(
        &self,
        mut settled: Settled,
        player_id: PlayerId,
        item: QueueItem,
    ) -> Result<CommandOutcome, EconomyError> {
        let snapshot = self.snapshot_in(&mut settled, player_id).await?;
        settled.transaction.commit().await?;
        Ok(CommandOutcome { item, snapshot })
    }
}

fn owned_of(config: &EconomyConfig, building: &Building) -> OwnedBuilding {
    let extract = match (building.kind, building.tile_resource) {
        (BuildingKind::Outpost, Some(resource)) => config
            .building_level(building.kind, building.level)
            .map(|def| {
                (
                    resource,
                    def.extract_per_richness * i64::from(building.richness),
                )
            })
            .filter(|(_, rate)| *rate > 0),
        _ => None,
    };
    OwnedBuilding {
        kind: building.kind,
        level: building.level,
        output_percent: if building.ruined {
            0
        } else if building.damaged {
            config.territory.damaged_output_percent
        } else {
            100
        },
        extract,
    }
}

fn refuge_bonus(
    config: &EconomyConfig,
    refuge_until: Option<DateTime<Utc>>,
    cursor: DateTime<Utc>,
) -> i64 {
    if refuge_until.is_some_and(|until| cursor < until) {
        config.refuge.production_bonus_percent
    } else {
        0
    }
}

/// Advance to `to`, splitting at the instant the refuge bonus ends so the
/// bonus applies to exactly the time it was active.
#[allow(clippy::too_many_arguments)]
fn advance_refuge(
    config: &EconomyConfig,
    level: i32,
    owned: &[OwnedBuilding],
    upkeep: i64,
    refuge_until: Option<DateTime<Utc>>,
    penalty: i64,
    stocks: &mut [StockState; RESOURCE_COUNT],
    starving: &mut Option<DateTime<Utc>>,
    to: DateTime<Utc>,
) {
    let cursor = stocks[0].updated_at;
    let mut step = |at: DateTime<Utc>, bonus: i64| {
        let derived = economy::derive(config, level, owned, upkeep, bonus - penalty);
        advance_tracking(stocks, &derived, at, starving);
    };
    match refuge_until {
        Some(until) if cursor < until && until < to => {
            step(until, config.refuge.production_bonus_percent);
            step(to, 0);
        }
        Some(until) if cursor < until => step(to, config.refuge.production_bonus_percent),
        _ => step(to, 0),
    }
}

/// Advance every pool and track when the food store ran dry under a negative
/// net rate, which is what starts desertion.
fn advance_tracking(
    stocks: &mut [StockState; RESOURCE_COUNT],
    derived: &Derived,
    to: DateTime<Utc>,
    starving: &mut Option<DateTime<Utc>>,
) {
    let food = ResourceKind::Food.index();
    let before = stocks[food];
    economy::advance(stocks, derived, to);
    let rate = derived.rates[food];
    if rate < 0 && stocks[food].amount == 0 {
        if starving.is_none() {
            let ran_dry = if before.amount > 0 {
                economy::seconds_to_empty(before.amount, before.remainder, rate)
            } else {
                0
            };
            *starving = Some(before.updated_at + TimeDelta::seconds(ran_dry));
        }
    } else {
        *starving = None;
    }
}

pub(crate) async fn persist_stocks(
    transaction: &mut Transaction<'static, Postgres>,
    player_id: PlayerId,
    stocks: &[StockState; RESOURCE_COUNT],
) -> Result<(), EconomyError> {
    for kind in ResourceKind::ALL {
        let stock = &stocks[kind.index()];
        sqlx::query(
            r#"
            UPDATE player_resources
            SET amount = $3, capacity = $4, production_per_hour = $5,
                accrual_remainder = $6, updated_at = $7
            WHERE player_id = $1 AND resource = $2
            "#,
        )
        .bind(player_id.as_uuid())
        .bind(kind.code())
        .bind(stock.amount)
        .bind(stock.capacity)
        .bind(stock.rate)
        .bind(stock.remainder)
        .bind(stock.updated_at)
        .execute(&mut **transaction)
        .await?;
    }
    Ok(())
}

fn seconds(value: i64) -> chrono::TimeDelta {
    chrono::TimeDelta::seconds(value)
}

fn is_unique_violation(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .and_then(|database_error| database_error.code())
        .is_some_and(|code| code == "23505")
}

async fn load_buildings(
    transaction: &mut Transaction<'static, Postgres>,
    player_id: PlayerId,
) -> Result<Vec<Building>, EconomyError> {
    let rows = sqlx::query_as::<_, BuildingRow>(
        r#"
        SELECT b.id, b.tile_id, t.q, t.r, b.kind, b.level, b.created_at, b.builder_player_id,
               b.culture, b.condition, b.captured_from, b.captured_at, t.resource AS tile_resource, t.richness
        FROM buildings b
        JOIN world_tiles t ON t.id = b.tile_id
        WHERE b.player_id = $1
        ORDER BY b.created_at, b.id
        "#,
    )
    .bind(player_id.as_uuid())
    .fetch_all(&mut **transaction)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(Building {
                id: BuildingId::from_uuid(row.id),
                player_id,
                tile_id: row.tile_id,
                q: row.q,
                r: row.r,
                kind: BuildingKind::from_code(row.kind)
                    .ok_or(EconomyError::Corrupt("invalid building kind"))?,
                level: row.level,
                created_at: row.created_at,
                builder_player_id: row.builder_player_id.map(PlayerId::from_uuid),
                culture: row.culture,
                damaged: row.condition != "intact",
                ruined: row.condition == "ruined",
                captured_from: row.captured_from.map(PlayerId::from_uuid),
                captured_at: row.captured_at,
                tile_resource: row.tile_resource.and_then(ResourceKind::from_code),
                richness: u8::try_from(row.richness).unwrap_or(0),
            })
        })
        .collect()
}

macro_rules! queue_select {
    ($tail:literal) => {
        concat!(
            "SELECT cq.id, cq.kind, cq.building_kind, cq.building_id, t.q, t.r, ",
            "cq.target_level, cq.cost, cq.started_at, cq.completes_at ",
            "FROM construction_queue cq LEFT JOIN world_tiles t ON t.id = cq.tile_id ",
            $tail
        )
    };
}

const QUEUE_SELECT_PENDING: &str = queue_select!(
    "WHERE cq.player_id = $1 AND cq.status = 'pending' ORDER BY cq.completes_at, cq.id"
);
const QUEUE_SELECT_DUE: &str = queue_select!(
    "WHERE cq.player_id = $1 AND cq.status = 'pending' AND cq.completes_at <= $2 \
     ORDER BY cq.completes_at, cq.id FOR UPDATE OF cq"
);

#[derive(Debug, FromRow)]
struct StockRow {
    resource: i16,
    amount: i64,
    capacity: i64,
    production_per_hour: i64,
    accrual_remainder: i64,
    updated_at: DateTime<Utc>,
    starving_since: Option<DateTime<Utc>>,
}

#[derive(Debug, FromRow)]
struct BuildingRow {
    id: Uuid,
    tile_id: i64,
    q: i32,
    r: i32,
    kind: i16,
    level: i32,
    created_at: DateTime<Utc>,
    builder_player_id: Option<Uuid>,
    culture: Option<String>,
    condition: String,
    captured_from: Option<Uuid>,
    captured_at: Option<DateTime<Utc>>,
    tile_resource: Option<i16>,
    richness: i16,
}

#[derive(Debug, FromRow)]
struct QueueRow {
    id: Uuid,
    kind: String,
    building_kind: Option<i16>,
    building_id: Option<Uuid>,
    q: Option<i32>,
    r: Option<i32>,
    target_level: i32,
    cost: serde_json::Value,
    started_at: DateTime<Utc>,
    completes_at: DateTime<Utc>,
}

impl QueueRow {
    fn into_item(self) -> Result<QueueItem, EconomyError> {
        Ok(QueueItem {
            id: QueueItemId::from_uuid(self.id),
            kind: QueueKind::parse(&self.kind)
                .ok_or(EconomyError::Corrupt("invalid queue kind"))?,
            building_kind: self
                .building_kind
                .map(|code| {
                    BuildingKind::from_code(code)
                        .ok_or(EconomyError::Corrupt("invalid building kind"))
                })
                .transpose()?,
            building_id: self.building_id.map(BuildingId::from_uuid),
            coord: match (self.q, self.r) {
                (Some(q), Some(r)) => Some(AxialCoord::new(q, r)),
                _ => None,
            },
            target_level: self.target_level,
            started_at: self.started_at,
            completes_at: self.completes_at,
        })
    }
}
