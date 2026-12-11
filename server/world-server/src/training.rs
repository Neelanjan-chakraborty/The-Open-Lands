//! The central training queue: troops are trained in batches, one batch at a
//! time per player. A batch takes one queue slot whatever its size; it is
//! trained in the player's best intact building of its unit kind, and when it
//! finishes it becomes an army standing next to that building.
//!
//! The cost is charged when a batch is queued; supply counts queued troops so
//! the cap can never be overbooked; upkeep starts when the army appears.
//! Batches complete lazily in the settle step (and from the scheduler).
//!
//! Lock order: player resources → settlement → training queue → armies.

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::{FromRow, Postgres, Transaction};
use tol_config::ResourceCost;
use tol_core::{combat, economy, hex, training, worldgen};
use tol_model::{AxialCoord, BuildingId, BuildingKind, PlayerId, Troops, UnitKind};
use uuid::Uuid;

use crate::{EconomyError, EconomySnapshot, MilitaryError, WorldService};

/// One queued batch.
#[derive(Debug, Clone)]
pub struct TrainingBatch {
    pub id: Uuid,
    pub building_id: BuildingId,
    pub building_kind: BuildingKind,
    pub q: i32,
    pub r: i32,
    pub kind: UnitKind,
    pub troops: i32,
    pub cost: ResourceCost,
    pub starts_at: DateTime<Utc>,
    pub completes_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct TrainingOutcome {
    pub queue: Vec<TrainingBatch>,
    /// Queue slots at the current settlement level.
    pub slots: i64,
    pub snapshot: EconomySnapshot,
}

#[derive(Debug, FromRow)]
struct BatchRow {
    id: Uuid,
    building_id: Uuid,
    building_kind: i16,
    q: i32,
    r: i32,
    unit_kind: i16,
    troops: i32,
    cost: serde_json::Value,
    starts_at: DateTime<Utc>,
    completes_at: DateTime<Utc>,
}

impl BatchRow {
    fn into_batch(self) -> Result<TrainingBatch, EconomyError> {
        Ok(TrainingBatch {
            id: self.id,
            building_id: BuildingId::from_uuid(self.building_id),
            building_kind: BuildingKind::from_code(self.building_kind)
                .ok_or(EconomyError::Corrupt("unknown training building"))?,
            q: self.q,
            r: self.r,
            kind: UnitKind::from_code(self.unit_kind)
                .ok_or(EconomyError::Corrupt("unknown unit kind"))?,
            troops: self.troops,
            cost: serde_json::from_value(self.cost)
                .map_err(|_| EconomyError::Corrupt("invalid stored cost"))?,
            starts_at: self.starts_at,
            completes_at: self.completes_at,
        })
    }
}

macro_rules! batch_select {
    ($tail:literal) => {
        concat!(
            "SELECT tq.id, tq.building_id, b.kind AS building_kind, t.q, t.r, ",
            "tq.unit_kind, tq.troops, tq.cost, tq.starts_at, tq.completes_at ",
            "FROM training_queue tq ",
            "JOIN buildings b ON b.id = tq.building_id ",
            "JOIN world_tiles t ON t.id = b.tile_id ",
            "WHERE tq.player_id = $1 ",
            $tail
        )
    };
}

impl WorldService {
    /// Queue `batches` batches of `kind`. Each batch is `batch_size` troops and one queue slot.
    pub async fn train(
        &self,
        player_id: PlayerId,
        kind: UnitKind,
        batches: i32,
    ) -> Result<TrainingOutcome, MilitaryError> {
        self.resolve_quietly().await;
        let config = &self.economy().military;
        if batches <= 0 || batches > config.max_training_batches * 4 {
            return Err(MilitaryError::InvalidTroops);
        }
        let mut settled = self.begin_settled(player_id).await?;
        let building = settled
            .buildings
            .iter()
            .filter(|b| !b.damaged && b.kind.trains() == Some(kind))
            .max_by_key(|b| b.level)
            .cloned()
            .ok_or(MilitaryError::NeedsTrainingBuilding)?;

        let queued = queued_batches(&mut settled.transaction, player_id).await?;
        let slots = config.training_slots(settled.level);
        if queued.len() as i64 + i64::from(batches) > slots {
            return Err(MilitaryError::TrainingQueueFull);
        }

        let per_batch = Troops::of(kind, config.batch_size);
        let mut ordered = Troops::default();
        for _ in 0..batches {
            ordered = ordered.plus(&per_batch);
        }
        let standing = self
            .standing_troops(&mut settled.transaction, player_id)
            .await?;
        let in_training = queued.iter().fold(Troops::default(), |sum, batch| {
            sum.plus(&Troops::of(batch.kind, batch.troops))
        });
        if economy::army_supply(config, &standing.plus(&in_training))
            + economy::army_supply(config, &ordered)
            > config.supply_cap(settled.level)
        {
            return Err(MilitaryError::SupplyExceeded);
        }

        let batch_cost = economy::recruit_cost(config, kind, config.batch_size)
            .ok_or(MilitaryError::InvalidTroops)?;
        let total_cost = batch_cost.scaled(i64::from(batches), 1);
        self.charge(&mut settled, player_id, &total_cost).await?;

        let tail = queued.last().map(|batch| batch.completes_at);
        let seconds = training::batch_seconds(config, kind, building.level);
        for (starts_at, completes_at) in training::schedule(tail, settled.now, seconds, batches) {
            sqlx::query(
                "INSERT INTO training_queue (id, world_id, player_id, building_id, unit_kind, \
                 troops, cost, starts_at, completes_at, created_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
            )
            .bind(Uuid::now_v7())
            .bind(self.record().id)
            .bind(player_id.as_uuid())
            .bind(building.id.as_uuid())
            .bind(kind.code())
            .bind(config.batch_size)
            .bind(json!(batch_cost))
            .bind(starts_at)
            .bind(completes_at)
            .bind(settled.now)
            .execute(&mut *settled.transaction)
            .await?;
        }
        self.event(
            &mut settled.transaction,
            player_id,
            "training.queued",
            json!({
                "kind": kind,
                "batches": batches,
                "troops": ordered,
                "building_id": building.id,
                "cost": total_cost,
            }),
        )
        .await?;

        let queue = queued_batches(&mut settled.transaction, player_id).await?;
        let snapshot = self.snapshot_in(&mut settled, player_id).await?;
        settled.transaction.commit().await?;
        Ok(TrainingOutcome {
            queue,
            slots,
            snapshot,
        })
    }

    /// The player's training queue (settling first, so finished batches have become armies).
    pub async fn training_queue(
        &self,
        player_id: PlayerId,
    ) -> Result<TrainingOutcome, MilitaryError> {
        let mut settled = self.begin_settled(player_id).await?;
        let queue = queued_batches(&mut settled.transaction, player_id).await?;
        let slots = self.economy().military.training_slots(settled.level);
        let snapshot = self.snapshot_in(&mut settled, player_id).await?;
        settled.transaction.commit().await?;
        Ok(TrainingOutcome {
            queue,
            slots,
            snapshot,
        })
    }

    /// Cancel one batch: its cost is refunded in full and every later batch moves up.
    pub async fn cancel_training(
        &self,
        player_id: PlayerId,
        batch_id: Uuid,
    ) -> Result<TrainingOutcome, MilitaryError> {
        let mut settled = self.begin_settled(player_id).await?;
        let queue = queued_batches(&mut settled.transaction, player_id).await?;
        let index = queue
            .iter()
            .position(|batch| batch.id == batch_id)
            .ok_or(MilitaryError::TrainingBatchNotFound)?;
        let cancelled = &queue[index];
        sqlx::query("DELETE FROM training_queue WHERE id = $1")
            .bind(batch_id)
            .execute(&mut *settled.transaction)
            .await?;
        self.refund(
            &mut settled.transaction,
            player_id.as_uuid(),
            &cancelled.cost,
            "training cancelled",
        )
        .await?;

        // Close the gap: later batches keep their durations and start where the previous one ends.
        let mut cursor = if index == 0 {
            settled.now
        } else {
            queue[index - 1].completes_at
        };
        for batch in &queue[index + 1..] {
            let length = batch.completes_at - batch.starts_at;
            let starts_at = if batch.starts_at <= settled.now {
                batch.starts_at
            } else {
                cursor.max(settled.now)
            };
            let completes_at = starts_at + length;
            sqlx::query(
                "UPDATE training_queue SET starts_at = $2, completes_at = $3 WHERE id = $1",
            )
            .bind(batch.id)
            .bind(starts_at)
            .bind(completes_at)
            .execute(&mut *settled.transaction)
            .await?;
            cursor = completes_at;
        }

        let rows: Vec<(i16, i64)> =
            sqlx::query_as("SELECT resource, amount FROM player_resources WHERE player_id = $1")
                .bind(player_id.as_uuid())
                .fetch_all(&mut *settled.transaction)
                .await?;
        for (resource, amount) in rows {
            if let Some(kind) = tol_model::ResourceKind::from_code(resource) {
                settled.stocks[kind.index()].amount = amount;
            }
        }
        self.event(
            &mut settled.transaction,
            player_id,
            "training.cancelled",
            json!({ "batch_id": batch_id, "kind": cancelled.kind, "refunded": cancelled.cost }),
        )
        .await?;

        let queue = queued_batches(&mut settled.transaction, player_id).await?;
        let slots = self.economy().military.training_slots(settled.level);
        let snapshot = self.snapshot_in(&mut settled, player_id).await?;
        settled.transaction.commit().await?;
        Ok(TrainingOutcome {
            queue,
            slots,
            snapshot,
        })
    }

    /// Turn every batch due by `now` into an army next to its building. Runs
    /// inside the settle step; returns the food upkeep the new armies add.
    pub(crate) async fn complete_training_in(
        &self,
        transaction: &mut Transaction<'static, Postgres>,
        player_id: PlayerId,
        now: DateTime<Utc>,
    ) -> Result<i64, EconomyError> {
        let due = sqlx::query_as::<_, BatchRow>(batch_select!(
            "AND tq.completes_at <= $2 ORDER BY tq.completes_at, tq.id FOR UPDATE OF tq"
        ))
        .bind(player_id.as_uuid())
        .bind(now)
        .fetch_all(&mut **transaction)
        .await?;
        let config = &self.economy().military;
        let mut upkeep = 0;
        for row in due {
            let batch = row.into_batch()?;
            let coord = self
                .muster_point(transaction, AxialCoord::new(batch.q, batch.r))
                .await?;
            let troops = Troops::of(batch.kind, batch.troops);
            let army_id = tol_model::ArmyId::new();
            let name = format!("{} {}", unit_label(batch.kind), short_id(batch.id));
            sqlx::query(
                "INSERT INTO armies (id, world_id, player_id, name, spearmen, archers, cavalry, \
                 q, r, ready_at, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $10)",
            )
            .bind(army_id.as_uuid())
            .bind(self.record().id)
            .bind(player_id.as_uuid())
            .bind(&name)
            .bind(troops.spearmen)
            .bind(troops.archers)
            .bind(troops.cavalry)
            .bind(coord.q)
            .bind(coord.r)
            .bind(batch.completes_at)
            .execute(&mut **transaction)
            .await?;
            sqlx::query("DELETE FROM training_queue WHERE id = $1")
                .bind(batch.id)
                .execute(&mut **transaction)
                .await?;
            upkeep += economy::army_upkeep(config, &troops);
            self.event(
                transaction,
                player_id,
                "army.trained",
                json!({
                    "army_id": army_id,
                    "batch_id": batch.id,
                    "building_id": batch.building_id,
                    "troops": troops,
                    "q": coord.q,
                    "r": coord.r,
                    "completed_at": batch.completes_at,
                }),
            )
            .await?;
        }
        Ok(upkeep)
    }

    /// Settle every player with a batch due, so armies appear without the owner acting.
    pub async fn complete_training_for_all(&self, limit: i64) -> Result<usize, EconomyError> {
        let players: Vec<(Uuid,)> = sqlx::query_as(
            "SELECT DISTINCT player_id FROM training_queue WHERE world_id = $1 \
             AND completes_at <= $2 LIMIT $3",
        )
        .bind(self.record().id)
        .bind(self.now())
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

    /// Where a batch trained at `site` musters: the first passable neighbouring
    /// tile without a building, or the building's own tile.
    async fn muster_point(
        &self,
        transaction: &mut Transaction<'static, Postgres>,
        site: AxialCoord,
    ) -> Result<AxialCoord, EconomyError> {
        let world = self.config();
        let neighbours = hex::neighbors(site);
        let qs: Vec<i32> = neighbours.iter().map(|c| c.q).collect();
        let rs: Vec<i32> = neighbours.iter().map(|c| c.r).collect();
        let built: Vec<(i32, i32)> = sqlx::query_as(
            "SELECT t.q, t.r FROM buildings b JOIN world_tiles t ON t.id = b.tile_id \
             WHERE t.world_id = $1 AND (t.q, t.r) IN (SELECT * FROM UNNEST($2::int[], $3::int[]))",
        )
        .bind(self.record().id)
        .bind(&qs)
        .bind(&rs)
        .fetch_all(&mut **transaction)
        .await?;
        Ok(neighbours
            .into_iter()
            .find(|coord| {
                worldgen::contains(&world, *coord)
                    && !built.contains(&(coord.q, coord.r))
                    && worldgen::generate_tile(&world, *coord)
                        .is_some_and(|tile| combat::movement_cost_percent(tile.terrain).is_some())
            })
            .unwrap_or(site))
    }
}

async fn queued_batches(
    transaction: &mut Transaction<'static, Postgres>,
    player_id: PlayerId,
) -> Result<Vec<TrainingBatch>, EconomyError> {
    sqlx::query_as::<_, BatchRow>(batch_select!("ORDER BY tq.completes_at, tq.id"))
        .bind(player_id.as_uuid())
        .fetch_all(&mut **transaction)
        .await?
        .into_iter()
        .map(BatchRow::into_batch)
        .collect()
}

fn unit_label(kind: UnitKind) -> &'static str {
    match kind {
        UnitKind::Spearman => "Spearmen",
        UnitKind::Archer => "Archers",
        UnitKind::Cavalry => "Cavalry",
    }
}

fn short_id(id: Uuid) -> String {
    id.simple().to_string()[24..28].to_uppercase()
}
