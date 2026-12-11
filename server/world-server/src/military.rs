//! Armies, movement orders, and server-side battle resolution.
//!
//! Clients only send intents (recruit, move). Arrivals are resolved lazily by
//! the server: a world-wide advisory lock serializes battles, they are processed
//! in `(arrives_at, id)` order, and every input is stored with the report so a
//! result can be replayed with `tol_core::combat::resolve`.
//!
//! Lock order: battle advisory lock → player resources (sorted by player) →
//! army rows → tile rows. Economy commands take resources first, so the
//! orders never conflict.

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::json;
use sqlx::{FromRow, Postgres, Transaction};
use tol_config::ResourceCost;
use tol_core::{combat, economy, pathfinding, realtime, worldgen};
use tol_model::{
    Army, ArmyId, ArmyStatus, AxialCoord, BattleId, BattleReport, PlayerId, ResourceKind,
    TerrainType, Troops, UnitKind,
};
use uuid::Uuid;

use crate::{EconomyError, EconomySnapshot, MilitaryError, WorldService, economy::Settled};

#[derive(Debug, Clone)]
pub struct RecruitOutcome {
    pub army: Army,
    pub snapshot: EconomySnapshot,
}

/// Everything needed to finish a battle later (also persisted for live fights).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct BattleCtx {
    pub army: Army,
    pub origin: AxialCoord,
    pub dest: AxialCoord,
    pub arrives_at: DateTime<Utc>,
    pub attacker: Uuid,
    pub defender: Uuid,
    pub defenders: Vec<Army>,
    pub defender_troops: Troops,
    pub militia: Troops,
    pub terrain_defense_percent: i64,
    pub fortification_percent: i64,
    pub seed: u64,
    pub on_own_land: bool,
    pub tile_class: String,
}

/// What the persistent rules need to know about a finished fight.
struct BattleSummary {
    attacker_strength: i64,
    defender_strength: i64,
    attacker_wins: bool,
    attacker_loss_percent: i64,
    defender_loss_percent: i64,
}

impl BattleSummary {
    fn from_sim(
        config: &tol_config::MilitaryConfig,
        attacker: &Troops,
        defender: &Troops,
        militia: &Troops,
        sim: &realtime::Outcome,
    ) -> Self {
        let power = |troops: &Troops| {
            UnitKind::ALL
                .iter()
                .map(|kind| {
                    config.unit(*kind).map_or(0, |def| def.attack) * i64::from(troops.get(*kind))
                })
                .sum::<i64>()
        };
        let percent = |before: &Troops, after: &Troops| {
            let total = before.total();
            if total == 0 {
                0
            } else {
                (total - after.total()) * 100 / total
            }
        };
        Self {
            attacker_strength: power(attacker),
            defender_strength: power(&defender.plus(militia)),
            attacker_wins: sim.winner == realtime::Side::Attacker,
            attacker_loss_percent: percent(attacker, &sim.attacker_survivors),
            defender_loss_percent: percent(defender, &sim.defender_survivors),
        }
    }
}

macro_rules! army_select {
    ($tail:literal) => {
        concat!(
            "SELECT id, player_id, name, spearmen, archers, cavalry, q, r, status, dest_q, ",
            "dest_r, departed_at, arrives_at, ready_at, created_at FROM armies ",
            $tail
        )
    };
}

macro_rules! battle_select {
    ($tail:literal) => {
        concat!(
            "SELECT id, attacker_player_id, defender_player_id, attacker_army_id, q, r, ",
            "occurred_at, seed, variance_percent, terrain_defense_percent, ",
            "fortification_percent, attacker_troops, defender_troops, militia, ",
            "attacker_strength, defender_strength, attacker_wins, attacker_loss_percent, ",
            "defender_loss_percent, attacker_losses, defender_losses, tile_captured, plunder, ",
            "settlement_fell, siege_breaches, mode, ticks, commands ",
            "FROM battles ",
            $tail
        )
    };
}

type TileFacts = (i64, i16, Option<Uuid>, Option<DateTime<Utc>>, String);

const MAX_RESOLVED_PER_CALL: usize = 200;

impl WorldService {
    pub async fn list_armies(&self, player_id: PlayerId) -> Result<Vec<Army>, MilitaryError> {
        self.resolve_quietly().await;
        // Finished training batches become armies in the settle step.
        let (due,): (bool,) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM training_queue WHERE player_id = $1 AND completes_at <= $2)",
        )
        .bind(player_id.as_uuid())
        .bind(self.now())
        .fetch_one(self.pool())
        .await?;
        if due {
            let settled = self.begin_settled(player_id).await?;
            settled.transaction.commit().await?;
        }
        let rows = sqlx::query_as::<_, ArmyRow>(army_select!(
            "WHERE player_id = $1 ORDER BY created_at, id"
        ))
        .bind(player_id.as_uuid())
        .fetch_all(self.pool())
        .await?;
        rows.into_iter().map(ArmyRow::into_army).collect()
    }

    /// Instant recruitment, bypassing the training queue. Players train
    /// through [`WorldService::train`]; this remains for tests and tools.
    pub async fn recruit(
        &self,
        player_id: PlayerId,
        name: Option<String>,
        troops: Troops,
    ) -> Result<RecruitOutcome, MilitaryError> {
        self.resolve_quietly().await;
        let config = &self.economy().military;
        validate_order(config.max_recruit_per_order, &troops)?;

        let mut settled = self.begin_settled(player_id).await?;
        check_training_buildings(&settled, &troops)?;
        let existing = self
            .standing_troops(&mut settled.transaction, player_id)
            .await?;
        let cap = config.supply_cap(settled.level);
        if economy::army_supply(config, &existing) + economy::army_supply(config, &troops) > cap {
            return Err(MilitaryError::SupplyExceeded);
        }

        let cost = order_cost(config, &troops);
        self.charge(&mut settled, player_id, &cost).await?;

        let (q, r): (i32, i32) = sqlx::query_as("SELECT q, r FROM world_tiles WHERE id = $1")
            .bind(settled.settlement_tile_id)
            .fetch_one(&mut *settled.transaction)
            .await?;
        let army_id = ArmyId::new();
        let name = name
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "Army".to_string());
        let ready_at = settled.now + TimeDelta::seconds(config.recruit_cooldown_seconds);
        sqlx::query(
            r#"
            INSERT INTO armies
                (id, world_id, player_id, name, spearmen, archers, cavalry, q, r, ready_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
            "#,
        )
        .bind(army_id.as_uuid())
        .bind(self.record().id)
        .bind(player_id.as_uuid())
        .bind(&name)
        .bind(troops.spearmen)
        .bind(troops.archers)
        .bind(troops.cavalry)
        .bind(q)
        .bind(r)
        .bind(ready_at)
        .execute(&mut *settled.transaction)
        .await?;

        settled.upkeep += economy::army_upkeep(config, &troops);
        self.refresh_rates(&mut settled, player_id).await?;
        self.event(
            &mut settled.transaction,
            player_id,
            "army.recruited",
            json!({ "army_id": army_id, "name": name, "troops": troops, "cost": cost }),
        )
        .await?;

        let army = self
            .load_army_in(&mut settled.transaction, army_id.as_uuid())
            .await?
            .ok_or(MilitaryError::ArmyNotFound)?;
        let snapshot = self.snapshot_in(&mut settled, player_id).await?;
        settled.transaction.commit().await?;
        Ok(RecruitOutcome { army, snapshot })
    }

    /// Instant reinforcement at the settlement, bypassing the training queue
    /// (tests and tools). Players train a batch and merge it instead.
    pub async fn reinforce(
        &self,
        player_id: PlayerId,
        army_id: ArmyId,
        troops: Troops,
    ) -> Result<RecruitOutcome, MilitaryError> {
        self.resolve_quietly().await;
        let config = &self.economy().military;
        validate_order(config.max_recruit_per_order, &troops)?;

        let mut settled = self.begin_settled(player_id).await?;
        let army = self
            .lock_own_army(&mut settled.transaction, player_id, army_id)
            .await?;
        if army.status != ArmyStatus::Idle {
            return Err(MilitaryError::ArmyNotIdle);
        }
        if army.ready_at > settled.now {
            return Err(MilitaryError::ArmyNotReady);
        }
        let (q, r): (i32, i32) = sqlx::query_as("SELECT q, r FROM world_tiles WHERE id = $1")
            .bind(settled.settlement_tile_id)
            .fetch_one(&mut *settled.transaction)
            .await?;
        if army.coord != AxialCoord::new(q, r) {
            return Err(MilitaryError::ArmyNotAtSettlement);
        }

        check_training_buildings(&settled, &troops)?;
        let existing = self
            .standing_troops(&mut settled.transaction, player_id)
            .await?;
        if economy::army_supply(config, &existing) + economy::army_supply(config, &troops)
            > config.supply_cap(settled.level)
        {
            return Err(MilitaryError::SupplyExceeded);
        }
        let cost = order_cost(config, &troops);
        self.charge(&mut settled, player_id, &cost).await?;

        let total = army.troops.plus(&troops);
        let ready_at = settled.now + TimeDelta::seconds(config.recruit_cooldown_seconds);
        sqlx::query(
            "UPDATE armies SET spearmen = $2, archers = $3, cavalry = $4, ready_at = $5 \
             WHERE id = $1",
        )
        .bind(army_id.as_uuid())
        .bind(total.spearmen)
        .bind(total.archers)
        .bind(total.cavalry)
        .bind(ready_at)
        .execute(&mut *settled.transaction)
        .await?;

        settled.upkeep += economy::army_upkeep(config, &troops);
        self.refresh_rates(&mut settled, player_id).await?;
        self.event(
            &mut settled.transaction,
            player_id,
            "army.reinforced",
            json!({ "army_id": army_id, "added": troops, "total": total, "cost": cost }),
        )
        .await?;

        let army = self
            .load_army_in(&mut settled.transaction, army_id.as_uuid())
            .await?
            .ok_or(MilitaryError::ArmyNotFound)?;
        let snapshot = self.snapshot_in(&mut settled, player_id).await?;
        settled.transaction.commit().await?;
        Ok(RecruitOutcome { army, snapshot })
    }

    pub async fn disband(
        &self,
        player_id: PlayerId,
        army_id: ArmyId,
    ) -> Result<EconomySnapshot, MilitaryError> {
        self.resolve_quietly().await;
        let config = &self.economy().military;
        let mut settled = self.begin_settled(player_id).await?;
        let army = self
            .lock_own_army(&mut settled.transaction, player_id, army_id)
            .await?;
        if army.status != ArmyStatus::Idle {
            return Err(MilitaryError::ArmyNotIdle);
        }
        sqlx::query("DELETE FROM armies WHERE id = $1")
            .bind(army_id.as_uuid())
            .execute(&mut *settled.transaction)
            .await?;
        settled.upkeep = (settled.upkeep - economy::army_upkeep(config, &army.troops)).max(0);
        self.refresh_rates(&mut settled, player_id).await?;
        self.event(
            &mut settled.transaction,
            player_id,
            "army.disbanded",
            json!({ "army_id": army_id, "troops": army.troops }),
        )
        .await?;
        let snapshot = self.snapshot_in(&mut settled, player_id).await?;
        settled.transaction.commit().await?;
        Ok(snapshot)
    }

    /// Fold `from` into `into`: both must be yours, idle and on the same tile.
    /// The merged army is ready when the later of the two is.
    pub async fn merge_armies(
        &self,
        player_id: PlayerId,
        from: ArmyId,
        into: ArmyId,
    ) -> Result<Army, MilitaryError> {
        self.resolve_quietly().await;
        if from == into {
            return Err(MilitaryError::CannotMerge);
        }
        let mut transaction = self.pool().begin().await?;
        // Lock both rows in id order so two opposite merges cannot deadlock.
        let (first, second) = if from.as_uuid() < into.as_uuid() {
            (from, into)
        } else {
            (into, from)
        };
        let a = self
            .lock_own_army(&mut transaction, player_id, first)
            .await?;
        let b = self
            .lock_own_army(&mut transaction, player_id, second)
            .await?;
        let (source, target) = if a.id == from { (a, b) } else { (b, a) };
        if source.status != ArmyStatus::Idle
            || target.status != ArmyStatus::Idle
            || source.coord != target.coord
        {
            return Err(MilitaryError::CannotMerge);
        }
        let total = target.troops.plus(&source.troops);
        let ready_at = target.ready_at.max(source.ready_at);
        sqlx::query("DELETE FROM armies WHERE id = $1")
            .bind(source.id.as_uuid())
            .execute(&mut *transaction)
            .await?;
        sqlx::query(
            "UPDATE armies SET spearmen = $2, archers = $3, cavalry = $4, ready_at = $5 \
             WHERE id = $1",
        )
        .bind(target.id.as_uuid())
        .bind(total.spearmen)
        .bind(total.archers)
        .bind(total.cavalry)
        .bind(ready_at)
        .execute(&mut *transaction)
        .await?;
        self.event(
            &mut transaction,
            player_id,
            "army.merged",
            json!({ "from": source.id, "into": target.id, "troops": total }),
        )
        .await?;
        let army = self
            .load_army_in(&mut transaction, target.id.as_uuid())
            .await?
            .ok_or(MilitaryError::ArmyNotFound)?;
        transaction.commit().await?;
        Ok(army)
    }

    pub async fn move_army(
        &self,
        player_id: PlayerId,
        army_id: ArmyId,
        destination: AxialCoord,
    ) -> Result<Army, MilitaryError> {
        self.resolve_quietly().await;
        let world = self.config();
        let config = &self.economy().military;
        if !worldgen::contains(&world, destination) {
            return Err(MilitaryError::InvalidDestination);
        }
        let generated = worldgen::generate_tile(&world, destination)
            .ok_or(MilitaryError::InvalidDestination)?;
        if combat::movement_cost_percent(generated.terrain).is_none() {
            return Err(MilitaryError::Impassable);
        }

        let mut transaction = self.pool().begin().await?;
        let army = self
            .lock_own_army(&mut transaction, player_id, army_id)
            .await?;
        let now = self.now();
        if army.status != ArmyStatus::Idle {
            return Err(MilitaryError::ArmyNotIdle);
        }
        if army.ready_at > now {
            return Err(MilitaryError::ArmyNotReady);
        }
        if army.coord == destination {
            return Err(MilitaryError::SameTile);
        }

        let target: Option<(Option<Uuid>, Option<DateTime<Utc>>)> = sqlx::query_as(
            "SELECT owner_player_id, protected_until FROM world_tiles \
             WHERE world_id = $1 AND q = $2 AND r = $3",
        )
        .bind(self.record().id)
        .bind(destination.q)
        .bind(destination.r)
        .fetch_optional(&mut *transaction)
        .await?;
        if let Some((Some(owner), until)) = target
            && owner != player_id.as_uuid()
        {
            if until.is_some_and(|until| until > now) {
                return Err(MilitaryError::Protected);
            }
            if !self
                .allied(&mut transaction, player_id.as_uuid(), owner, now)
                .await?
                && self
                    .war_between(&mut transaction, player_id.as_uuid(), owner, now)
                    .await?
                    .is_none()
            {
                return Err(MilitaryError::NoWar);
            }
        }

        let speed = UnitKind::ALL
            .iter()
            .filter(|kind| army.troops.get(**kind) > 0)
            .filter_map(|kind| config.unit(*kind).map(|def| def.speed_percent))
            .min()
            .ok_or(MilitaryError::InvalidTroops)?;
        let path = pathfinding::find_path(
            &world,
            army.coord,
            destination,
            config.max_move_distance,
            config.seconds_per_tile,
            speed,
        )
        .ok_or(MilitaryError::Unreachable)?;
        let arrives_at = now + TimeDelta::seconds(path.seconds);
        let walked: Vec<AxialCoord> = std::iter::once(army.coord)
            .chain(path.tiles.iter().copied())
            .collect();
        self.record_traffic(&mut transaction, &walked, now).await?;

        sqlx::query(
            r#"
            UPDATE armies
            SET status = 'moving', dest_q = $2, dest_r = $3, departed_at = $4, arrives_at = $5
            WHERE id = $1 AND status = 'idle'
            "#,
        )
        .bind(army_id.as_uuid())
        .bind(destination.q)
        .bind(destination.r)
        .bind(now)
        .bind(arrives_at)
        .execute(&mut *transaction)
        .await?;
        self.event(
            &mut transaction,
            player_id,
            "army.moved",
            json!({
                "army_id": army_id,
                "from": { "q": army.coord.q, "r": army.coord.r },
                "to": { "q": destination.q, "r": destination.r },
                "arrives_at": arrives_at,
                "tiles": path.tiles.len(),
            }),
        )
        .await?;
        let moved = self
            .load_army_in(&mut transaction, army_id.as_uuid())
            .await?
            .ok_or(MilitaryError::ArmyNotFound)?;
        transaction.commit().await?;
        Ok(moved)
    }

    pub async fn battles(
        &self,
        player_id: PlayerId,
        limit: i64,
    ) -> Result<Vec<BattleReport>, MilitaryError> {
        self.resolve_quietly().await;
        let rows = sqlx::query_as::<_, BattleRow>(battle_select!(
            "WHERE attacker_player_id = $1 OR defender_player_id = $1 \
             ORDER BY occurred_at DESC, id LIMIT $2"
        ))
        .bind(player_id.as_uuid())
        .bind(limit.clamp(1, 100))
        .fetch_all(self.pool())
        .await?;
        rows.into_iter().map(BattleRow::into_report).collect()
    }

    pub async fn battle(
        &self,
        player_id: PlayerId,
        battle_id: BattleId,
    ) -> Result<BattleReport, MilitaryError> {
        let row = sqlx::query_as::<_, BattleRow>(battle_select!(
            "WHERE id = $1 AND (attacker_player_id = $2 OR defender_player_id = $2)"
        ))
        .bind(battle_id.as_uuid())
        .bind(player_id.as_uuid())
        .fetch_optional(self.pool())
        .await?
        .ok_or(MilitaryError::BattleNotFound)?;
        row.into_report()
    }

    /// Resolve every army whose arrival time has passed, oldest first.
    /// Idempotent and safe to call from any number of tasks at once.
    pub async fn resolve_due_arrivals(&self) -> Result<usize, MilitaryError> {
        let mut resolved = 0;
        for _ in 0..MAX_RESOLVED_PER_CALL {
            let due: Option<(Uuid, Uuid, DateTime<Utc>)> = sqlx::query_as(
                "SELECT id, player_id, arrives_at FROM armies \
                 WHERE world_id = $1 AND status = 'moving' AND arrives_at <= $2 \
                 ORDER BY arrives_at, id LIMIT 1",
            )
            .bind(self.record().id)
            .bind(self.now())
            .fetch_optional(self.pool())
            .await?;
            let Some((army_id, attacker, arrives_at)) = due else {
                break;
            };
            if self.resolve_arrival(army_id, attacker, arrives_at).await? {
                resolved += 1;
            }
        }
        Ok(resolved)
    }

    pub(crate) async fn resolve_quietly(&self) {
        if let Err(error) = self.resolve_due_arrivals().await {
            tracing::error!(error = ?error, "failed to resolve due army arrivals");
        }
    }

    async fn resolve_arrival(
        &self,
        army_id: Uuid,
        attacker: Uuid,
        arrives_at: DateTime<Utc>,
    ) -> Result<bool, MilitaryError> {
        let config = &self.economy().military;
        let world = self.record();

        let Some((dest_q, dest_r)): Option<(i32, i32)> =
            sqlx::query_as("SELECT dest_q, dest_r FROM armies WHERE id = $1 AND status = 'moving'")
                .bind(army_id)
                .fetch_optional(self.pool())
                .await?
        else {
            return Ok(false);
        };
        let dest = AxialCoord::new(dest_q, dest_r);

        let hint: Option<(Option<Uuid>,)> = sqlx::query_as(
            "SELECT owner_player_id FROM world_tiles WHERE world_id = $1 AND q = $2 AND r = $3",
        )
        .bind(world.id)
        .bind(dest_q)
        .bind(dest_r)
        .fetch_optional(self.pool())
        .await?;
        let hinted_owner = hint.and_then(|(owner,)| owner);

        let mut involved = vec![attacker];
        if let Some(owner) = hinted_owner
            && owner != attacker
        {
            involved.push(owner);
        }
        for player in &involved {
            self.settle_at(*player, arrives_at).await?;
        }

        let mut tx = self.pool().begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("battle:{}:{}:{}", world.id, dest_q, dest_r))
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "SELECT 1 FROM player_resources WHERE player_id = ANY($1) \
             ORDER BY player_id, resource FOR UPDATE",
        )
        .bind(&involved)
        .fetch_all(&mut *tx)
        .await?;

        let Some(army) = sqlx::query_as::<_, ArmyRow>(army_select!(
            "WHERE id = $1 AND status = 'moving' AND arrives_at <= $2 FOR UPDATE"
        ))
        .bind(army_id)
        .bind(self.now())
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(false);
        };
        let army = army.into_army()?;
        let origin = army.coord;

        let older: Option<(Uuid,)> = sqlx::query_as(
            "SELECT id FROM armies WHERE world_id = $1 AND status = 'moving' \
             AND dest_q = $2 AND dest_r = $3 AND arrives_at <= $4 \
             AND (arrives_at, id) < ($5, $6) LIMIT 1",
        )
        .bind(world.id)
        .bind(dest_q)
        .bind(dest_r)
        .bind(self.now())
        .bind(arrives_at)
        .bind(army_id)
        .fetch_optional(&mut *tx)
        .await?;
        if older.is_some() {
            return Ok(true);
        }

        let tile: Option<TileFacts> = sqlx::query_as(
            "SELECT id, terrain, owner_player_id, protected_until, tile_class FROM world_tiles \
             WHERE world_id = $1 AND q = $2 AND r = $3 FOR UPDATE",
        )
        .bind(world.id)
        .bind(dest_q)
        .bind(dest_r)
        .fetch_optional(&mut *tx)
        .await?;
        let (tile_id, terrain, owner, protected_until, tile_class) = match tile {
            Some((id, terrain, owner, protected, class)) => {
                (Some(id), terrain, owner, protected, class)
            }
            None => (None, 0, None, None, "frontier".to_string()),
        };
        if owner.is_some_and(|owner| !involved.contains(&owner)) {
            return Ok(true);
        }

        let attacker_id = PlayerId::from_uuid(attacker);
        let mut hostile = owner.filter(|owner| *owner != attacker);
        if let Some(other) = hostile
            && self.allied(&mut tx, attacker, other, arrives_at).await?
        {
            hostile = None; // allied land: the army is welcome
        }
        let repel = |reason: &'static str| {
            (
                "UPDATE armies SET status = 'idle', dest_q = NULL, dest_r = NULL, \
                 departed_at = NULL, arrives_at = NULL, ready_at = $2 WHERE id = $1",
                reason,
            )
        };

        // Who, if anyone, does the arriving army fight? The owner of hostile
        // land, or enemy armies standing on land that is not theirs.
        let mut defender = None;
        let mut on_own_land = false;
        if let Some(owner) = hostile {
            if self
                .war_between(&mut tx, attacker, owner, arrives_at)
                .await?
                .is_none()
            {
                let (sql, reason) = repel("no_war");
                sqlx::query(sql)
                    .bind(army_id)
                    .bind(arrives_at)
                    .execute(&mut *tx)
                    .await?;
                self.event(
                    &mut tx,
                    attacker_id,
                    "army.repelled",
                    json!({ "army_id": army_id, "q": dest_q, "r": dest_r, "reason": reason }),
                )
                .await?;
                tx.commit().await?;
                return Ok(true);
            }
            defender = Some(owner);
            on_own_land = true;
        } else {
            let others: Vec<(Uuid,)> = sqlx::query_as(
                "SELECT DISTINCT player_id FROM armies WHERE world_id = $1 AND status = 'idle' \
                 AND q = $2 AND r = $3 AND player_id <> $4 ORDER BY player_id",
            )
            .bind(world.id)
            .bind(dest_q)
            .bind(dest_r)
            .bind(attacker)
            .fetch_all(&mut *tx)
            .await?;
            for (other,) in others {
                if self
                    .war_between(&mut tx, attacker, other, arrives_at)
                    .await?
                    .is_some()
                {
                    defender = Some(other);
                    break;
                }
            }
        }

        let Some(defender) = defender else {
            sqlx::query(
                "UPDATE armies SET status = 'idle', q = $2, r = $3, dest_q = NULL, dest_r = NULL, \
                 departed_at = NULL, arrives_at = NULL, ready_at = $4 WHERE id = $1",
            )
            .bind(army_id)
            .bind(dest_q)
            .bind(dest_r)
            .bind(arrives_at)
            .execute(&mut *tx)
            .await?;
            self.note_intel(&mut tx, attacker, dest, arrives_at).await?;
            self.event(
                &mut tx,
                attacker_id,
                "army.arrived",
                json!({ "army_id": army_id, "q": dest_q, "r": dest_r }),
            )
            .await?;
            tx.commit().await?;
            return Ok(true);
        };

        if on_own_land && protected_until.is_some_and(|until| until > arrives_at) {
            let (sql, reason) = repel("protected");
            sqlx::query(sql)
                .bind(army_id)
                .bind(arrives_at)
                .execute(&mut *tx)
                .await?;
            self.event(
                &mut tx,
                attacker_id,
                "army.repelled",
                json!({ "army_id": army_id, "q": dest_q, "r": dest_r, "reason": reason }),
            )
            .await?;
            tx.commit().await?;
            return Ok(true);
        }

        let mut defenders = sqlx::query_as::<_, ArmyRow>(army_select!(
            "WHERE world_id = $1 AND q = $2 AND r = $3 AND status = 'idle' AND player_id = $4 \
             ORDER BY id FOR UPDATE"
        ))
        .bind(world.id)
        .bind(dest_q)
        .bind(dest_r)
        .bind(defender)
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .map(ArmyRow::into_army)
        .collect::<Result<Vec<_>, _>>()?;
        if on_own_land {
            let ally_ids = self
                .allied_defenders(&mut tx, defender, dest, arrives_at)
                .await?;
            if !ally_ids.is_empty() {
                let allies =
                    sqlx::query_as::<_, ArmyRow>(army_select!("WHERE id = ANY($1) ORDER BY id"))
                        .bind(&ally_ids)
                        .fetch_all(&mut *tx)
                        .await?
                        .into_iter()
                        .map(ArmyRow::into_army)
                        .collect::<Result<Vec<_>, _>>()?;
                defenders.extend(allies);
            }
        }
        let defender_troops = defenders
            .iter()
            .fold(Troops::default(), |total, army| total.plus(&army.troops));

        let settlement_level: Option<(i32,)> = match tile_id.filter(|_| on_own_land) {
            Some(id) => {
                sqlx::query_as("SELECT level FROM settlements WHERE tile_id = $1")
                    .bind(id)
                    .fetch_optional(&mut *tx)
                    .await?
            }
            None => None,
        };
        let militia = settlement_level.map_or(Troops::default(), |(level,)| {
            Troops::new(config.militia_per_level * level, 0, 0)
        });
        let fortification_percent = settlement_level.map_or(0, |(level,)| {
            config.settlement_fortification_percent
                + config.fortification_per_level_percent * i64::from((level - 1).max(0))
        });
        let mut militia = militia;
        let mut fortification_percent = fortification_percent;
        if on_own_land && let Some(id) = tile_id {
            let post: Option<(i32, String)> = sqlx::query_as(
                "SELECT level, condition FROM buildings WHERE tile_id = $1 AND kind = $2",
            )
            .bind(id)
            .bind(tol_model::BuildingKind::Outpost.code())
            .fetch_optional(&mut *tx)
            .await?;
            if let Some((level, condition)) = post
                && condition == "intact"
                && let Some(def) = self
                    .economy()
                    .building_level(tol_model::BuildingKind::Outpost, level)
            {
                fortification_percent += def.fortification_percent;
                militia = militia.plus(&Troops::new(def.militia, 0, 0));
            }
        }
        let terrain_defense_percent =
            TerrainType::from_code(terrain).map_or(0, combat::terrain_defense_percent);

        let seed = combat::battle_seed(world.seed, army_id, dest, arrives_at.timestamp_millis());
        let sim_input = realtime::SimInput {
            seed,
            attacker: army.troops,
            defender: defender_troops,
            militia,
            terrain_defense_percent,
            fortification_percent,
            variance_percent: config.variance_percent,
        };
        // Offline or unwatched clashes are fought headless: same engine, same
        // rules, resolved instantly, so nobody ever waits for a match.
        let mut battle = realtime::Battle::new(config, sim_input);
        battle.run(&[]);
        let sim = battle
            .outcome()
            .cloned()
            .ok_or(MilitaryError::Corrupt("battle did not finish"))?;
        let ctx = BattleCtx {
            army: army.clone(),
            origin,
            dest,
            arrives_at,
            attacker,
            defender,
            defenders: defenders.clone(),
            defender_troops,
            militia,
            terrain_defense_percent,
            fortification_percent,
            seed,
            on_own_land,
            tile_class: tile_class.clone(),
        };
        if self.live_wanted(attacker, defender) {
            return self.begin_live(tx, ctx).await;
        }
        self.conclude_battle(tx, ctx, sim, Vec::new(), "sim").await
    }

    /// Apply a finished fight to the world: losses, plunder, sieges, history.
    /// Shared by instant (headless) and human-commanded battles.
    pub(crate) async fn conclude_battle(
        &self,
        mut tx: Transaction<'static, Postgres>,
        ctx: BattleCtx,
        sim: realtime::Outcome,
        commands: Vec<(i64, realtime::Command)>,
        mode: &str,
    ) -> Result<bool, MilitaryError> {
        let BattleCtx {
            army,
            origin,
            dest,
            arrives_at,
            attacker,
            defender,
            defenders,
            defender_troops,
            militia,
            terrain_defense_percent,
            fortification_percent,
            seed,
            on_own_land,
            tile_class,
        } = ctx;
        let config = &self.economy().military;
        let world = self.record();
        let army_id = army.id.as_uuid();
        let attacker_id = PlayerId::from_uuid(attacker);
        let (dest_q, dest_r) = (dest.q, dest.r);
        let outcome =
            BattleSummary::from_sim(config, &army.troops, &defender_troops, &militia, &sim);

        let attacker_survivors = sim.attacker_survivors;
        let attacker_losses = army.troops.minus(&attacker_survivors);
        let mut defender_losses = Troops::default();
        for kind in UnitKind::ALL {
            let mut left = sim.defender_survivors.get(kind);
            for defending in &defenders {
                let keep = defending.troops.get(kind).min(left);
                left -= keep;
                let lost = defending.troops.get(kind) - keep;
                defender_losses.set(kind, defender_losses.get(kind) + lost);
            }
        }
        let mut pool = sim.defender_survivors;
        let mut by_player: Vec<(Uuid, Troops, Troops)> = Vec::new();
        for defending in &defenders {
            let mut remaining = Troops::default();
            for kind in UnitKind::ALL {
                let keep = defending.troops.get(kind).min(pool.get(kind));
                pool.set(kind, pool.get(kind) - keep);
                remaining.set(kind, keep);
            }
            let owner = defending.player_id.as_uuid();
            let lost = defending.troops.minus(&remaining);
            match by_player.iter_mut().find(|(id, ..)| *id == owner) {
                Some((_, entered, lost_total)) => {
                    *entered = entered.plus(&defending.troops);
                    *lost_total = lost_total.plus(&lost);
                }
                None => by_player.push((owner, defending.troops, lost)),
            }
            if remaining.is_empty() {
                sqlx::query("DELETE FROM armies WHERE id = $1")
                    .bind(defending.id.as_uuid())
                    .execute(&mut *tx)
                    .await?;
            } else {
                sqlx::query(
                    "UPDATE armies SET spearmen = $2, archers = $3, cavalry = $4, status = 'idle' WHERE id = $1",
                )
                .bind(defending.id.as_uuid())
                .bind(remaining.spearmen)
                .bind(remaining.archers)
                .bind(remaining.cavalry)
                .execute(&mut *tx)
                .await?;
            }
        }

        if attacker_survivors.is_empty() {
            sqlx::query("DELETE FROM armies WHERE id = $1")
                .bind(army_id)
                .execute(&mut *tx)
                .await?;
        } else {
            // The winner holds the ground; a beaten army that escaped falls back.
            let (stand_q, stand_r) = if outcome.attacker_wins {
                (dest_q, dest_r)
            } else {
                (origin.q, origin.r)
            };
            sqlx::query(
                "UPDATE armies SET spearmen = $2, archers = $3, cavalry = $4, status = 'idle', \
                 q = $5, r = $6, dest_q = NULL, dest_r = NULL, departed_at = NULL, \
                 arrives_at = NULL, ready_at = $7 WHERE id = $1",
            )
            .bind(army_id)
            .bind(attacker_survivors.spearmen)
            .bind(attacker_survivors.archers)
            .bind(attacker_survivors.cavalry)
            .bind(stand_q)
            .bind(stand_r)
            .bind(arrives_at + TimeDelta::seconds(config.battle_cooldown_seconds))
            .execute(&mut *tx)
            .await?;
        }

        let homeland_tile = on_own_land && tile_class == "homeland";
        let (plunder_allowed, siege_id) = self
            .apply_battle_to_siege(
                &mut tx,
                attacker,
                defender,
                dest,
                outcome.attacker_wins,
                homeland_tile,
                arrives_at,
            )
            .await?;
        let mut plunder = [0_i64; 4];
        if outcome.attacker_wins && plunder_allowed {
            plunder = self
                .plunder(&mut tx, attacker, defender, config.plunder_percent)
                .await?;
        }
        if let Some(war) = self
            .war_between(&mut tx, attacker, defender, arrives_at)
            .await?
        {
            self.extend_war_if_needed(&mut tx, war, arrives_at).await?;
        }
        self.note_intel(&mut tx, attacker, dest, arrives_at).await?;
        let (captured, settlement_fell, siege_breaches) = (false, false, 0_i32);

        let battle_id = BattleId::new();
        sqlx::query(
            r#"
            INSERT INTO battles
                (id, world_id, attacker_player_id, defender_player_id, attacker_army_id, q, r,
                 occurred_at, seed, variance_percent, terrain_defense_percent,
                 fortification_percent, attacker_troops, defender_troops, militia,
                 attacker_strength, defender_strength, attacker_wins, attacker_loss_percent,
                 defender_loss_percent, attacker_losses, defender_losses, tile_captured, plunder,
                 settlement_fell, siege_breaches, ticks, commands, mode)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17,
                    $18, $19, $20, $21, $22, $23, $24, $25, $26, $27, $28, $29)
            "#,
        )
        .bind(battle_id.as_uuid())
        .bind(world.id)
        .bind(attacker)
        .bind(defender)
        .bind(army_id)
        .bind(dest_q)
        .bind(dest_r)
        .bind(arrives_at)
        .bind(seed.cast_signed())
        .bind(i32::try_from(config.variance_percent).unwrap_or(0))
        .bind(i32::try_from(terrain_defense_percent).unwrap_or(0))
        .bind(i32::try_from(fortification_percent).unwrap_or(0))
        .bind(json!(army.troops))
        .bind(json!(defender_troops))
        .bind(json!(militia))
        .bind(outcome.attacker_strength)
        .bind(outcome.defender_strength)
        .bind(outcome.attacker_wins)
        .bind(i32::try_from(outcome.attacker_loss_percent).unwrap_or(0))
        .bind(i32::try_from(outcome.defender_loss_percent).unwrap_or(0))
        .bind(json!(attacker_losses))
        .bind(json!(defender_losses))
        .bind(captured)
        .bind(json!(plunder))
        .bind(settlement_fell)
        .bind(siege_breaches)
        .bind(i32::try_from(sim.ticks).unwrap_or(i32::MAX))
        .bind(json!(commands))
        .bind(mode)
        .execute(&mut *tx)
        .await?;

        let war_id = self
            .war_between(&mut tx, attacker, defender, arrives_at)
            .await?;
        let attacker_kingdom = Self::kingdom_of(&mut tx, attacker).await?;
        let mut rows: Vec<(Uuid, &str, bool, Troops, Troops, serde_json::Value)> = vec![(
            attacker,
            "attacker",
            outcome.attacker_wins,
            army.troops,
            attacker_losses,
            json!(plunder),
        )];
        for (player, entered, lost) in &by_player {
            rows.push((
                *player,
                if *player == defender {
                    "defender"
                } else {
                    "ally_defender"
                },
                !outcome.attacker_wins,
                *entered,
                *lost,
                json!([0, 0, 0, 0]),
            ));
        }
        if !by_player.iter().any(|(player, ..)| *player == defender) {
            rows.push((
                defender,
                "defender",
                !outcome.attacker_wins,
                Troops::default(),
                Troops::default(),
                json!([0, 0, 0, 0]),
            ));
        }
        for (player, role, won, entered, lost, gained) in rows {
            let kingdom = if player == attacker {
                attacker_kingdom
            } else {
                Self::kingdom_of(&mut tx, player).await?
            };
            let opponent = if player == attacker {
                defender
            } else {
                attacker
            };
            sqlx::query(
                "INSERT INTO battle_participants (battle_id, world_id, player_id, kingdom_id, role, \
                 war_id, siege_id, homeland, won, troops_in, troops_lost, plunder, opponent_player_id, \
                 occurred_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
            )
            .bind(battle_id.as_uuid())
            .bind(world.id)
            .bind(player)
            .bind(kingdom)
            .bind(role)
            .bind(war_id)
            .bind(siege_id)
            .bind(homeland_tile)
            .bind(won)
            .bind(json!(entered))
            .bind(json!(lost))
            .bind(gained)
            .bind(opponent)
            .bind(arrives_at)
            .execute(&mut *tx)
            .await?;
        }

        let payload = json!({
            "battle_id": battle_id,
            "q": dest_q,
            "r": dest_r,
            "origin": { "q": origin.q, "r": origin.r },
            "attacker_wins": outcome.attacker_wins,
            "tile_captured": captured,
        });
        self.event(&mut tx, attacker_id, "battle.resolved", payload.clone())
            .await?;
        self.event(
            &mut tx,
            PlayerId::from_uuid(defender),
            "battle.resolved",
            payload,
        )
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    pub(crate) async fn settle_at(
        &self,
        player: Uuid,
        at: DateTime<Utc>,
    ) -> Result<(), MilitaryError> {
        match self.begin_settled_at(PlayerId::from_uuid(player), at).await {
            Ok(settled) => {
                settled.transaction.commit().await?;
                Ok(())
            }
            Err(EconomyError::SettlementNotFound) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// Move `percent` of the defender's stockpile to the attacker, bounded by
    /// the attacker's free storage. Resources are conserved.
    async fn plunder(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        attacker: Uuid,
        defender: Uuid,
        percent: i64,
    ) -> Result<[i64; 4], MilitaryError> {
        let rows: Vec<(Uuid, i16, i64, i64)> = sqlx::query_as(
            "SELECT player_id, resource, amount, capacity FROM player_resources \
             WHERE player_id = ANY($1)",
        )
        .bind(vec![attacker, defender])
        .fetch_all(&mut **tx)
        .await?;

        let mut moved = [0_i64; 4];
        for kind in ResourceKind::ALL {
            let find = |player: Uuid| {
                rows.iter()
                    .find(|(id, resource, ..)| *id == player && *resource == kind.code())
                    .map(|(_, _, amount, capacity)| (*amount, *capacity))
            };
            let (Some((taken_from, _)), Some((have, capacity))) = (find(defender), find(attacker))
            else {
                continue;
            };
            let amount = (taken_from * percent / 100).min((capacity - have).max(0));
            if amount <= 0 {
                continue;
            }
            for (player, delta) in [(defender, -amount), (attacker, amount)] {
                sqlx::query(
                    "UPDATE player_resources SET amount = amount + $3 \
                     WHERE player_id = $1 AND resource = $2",
                )
                .bind(player)
                .bind(kind.code())
                .bind(delta)
                .execute(&mut **tx)
                .await?;
            }
            moved[kind.index()] = amount;
        }
        Ok(moved)
    }

    pub(crate) async fn standing_troops(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        player_id: PlayerId,
    ) -> Result<Troops, MilitaryError> {
        let (spearmen, archers, cavalry): (i64, i64, i64) = sqlx::query_as(
            "SELECT COALESCE(SUM(spearmen), 0)::BIGINT, COALESCE(SUM(archers), 0)::BIGINT, \
             COALESCE(SUM(cavalry), 0)::BIGINT FROM armies WHERE player_id = $1",
        )
        .bind(player_id.as_uuid())
        .fetch_one(&mut **tx)
        .await?;
        let clamp = |value: i64| i32::try_from(value).unwrap_or(i32::MAX);
        Ok(Troops::new(clamp(spearmen), clamp(archers), clamp(cavalry)))
    }

    async fn lock_own_army(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        player_id: PlayerId,
        army_id: ArmyId,
    ) -> Result<Army, MilitaryError> {
        sqlx::query_as::<_, ArmyRow>(army_select!("WHERE id = $1 AND player_id = $2 FOR UPDATE"))
            .bind(army_id.as_uuid())
            .bind(player_id.as_uuid())
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(MilitaryError::ArmyNotFound)?
            .into_army()
    }

    async fn load_army_in(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        army_id: Uuid,
    ) -> Result<Option<Army>, MilitaryError> {
        sqlx::query_as::<_, ArmyRow>(army_select!("WHERE id = $1"))
            .bind(army_id)
            .fetch_optional(&mut **tx)
            .await?
            .map(ArmyRow::into_army)
            .transpose()
    }
}

/// The Town Hall trains builders, never troops: every unit kind in the order needs a finished, undamaged
/// building of the matching kind (barracks, archery range or stable).
fn check_training_buildings(settled: &Settled, troops: &Troops) -> Result<(), MilitaryError> {
    for kind in tol_model::UnitKind::ALL {
        if troops.get(kind) <= 0 {
            continue;
        }
        let trained = settled
            .buildings
            .iter()
            .any(|b| !b.damaged && b.kind.trains() == Some(kind));
        if !trained {
            return Err(MilitaryError::NeedsTrainingBuilding);
        }
    }
    Ok(())
}

fn validate_order(max: i32, troops: &Troops) -> Result<(), MilitaryError> {
    if !troops.is_valid()
        || troops.is_empty()
        || troops.total() > i64::from(max)
        || UnitKind::ALL.iter().any(|kind| troops.get(*kind) > max)
    {
        return Err(MilitaryError::InvalidTroops);
    }
    Ok(())
}

fn order_cost(config: &tol_config::MilitaryConfig, troops: &Troops) -> ResourceCost {
    let mut total = ResourceCost::default();
    for kind in UnitKind::ALL {
        let count = troops.get(kind);
        if count == 0 {
            continue;
        }
        if let Some(cost) = economy::recruit_cost(config, kind, count) {
            total.food += cost.food;
            total.wood += cost.wood;
            total.stone += cost.stone;
            total.gold += cost.gold;
        }
    }
    total
}

#[derive(Debug, FromRow)]
struct ArmyRow {
    id: Uuid,
    player_id: Uuid,
    name: String,
    spearmen: i32,
    archers: i32,
    cavalry: i32,
    q: i32,
    r: i32,
    status: String,
    dest_q: Option<i32>,
    dest_r: Option<i32>,
    departed_at: Option<DateTime<Utc>>,
    arrives_at: Option<DateTime<Utc>>,
    ready_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
}

impl ArmyRow {
    fn into_army(self) -> Result<Army, MilitaryError> {
        Ok(Army {
            id: ArmyId::from_uuid(self.id),
            player_id: PlayerId::from_uuid(self.player_id),
            name: self.name,
            troops: Troops::new(self.spearmen, self.archers, self.cavalry),
            coord: AxialCoord::new(self.q, self.r),
            status: ArmyStatus::parse(&self.status)
                .ok_or(MilitaryError::Corrupt("invalid army status"))?,
            destination: match (self.dest_q, self.dest_r) {
                (Some(q), Some(r)) => Some(AxialCoord::new(q, r)),
                _ => None,
            },
            departed_at: self.departed_at,
            arrives_at: self.arrives_at,
            ready_at: self.ready_at,
            created_at: self.created_at,
        })
    }
}

#[derive(Debug, FromRow)]
struct BattleRow {
    id: Uuid,
    attacker_player_id: Uuid,
    defender_player_id: Option<Uuid>,
    attacker_army_id: Uuid,
    q: i32,
    r: i32,
    occurred_at: DateTime<Utc>,
    seed: i64,
    variance_percent: i32,
    terrain_defense_percent: i32,
    fortification_percent: i32,
    attacker_troops: serde_json::Value,
    defender_troops: serde_json::Value,
    militia: serde_json::Value,
    attacker_strength: i64,
    defender_strength: i64,
    attacker_wins: bool,
    attacker_loss_percent: i32,
    defender_loss_percent: i32,
    attacker_losses: serde_json::Value,
    defender_losses: serde_json::Value,
    tile_captured: bool,
    plunder: serde_json::Value,
    settlement_fell: bool,
    siege_breaches: i32,
    mode: String,
    ticks: i32,
    commands: serde_json::Value,
}

impl BattleRow {
    fn into_report(self) -> Result<BattleReport, MilitaryError> {
        let troops = |value: serde_json::Value| {
            serde_json::from_value::<Troops>(value)
                .map_err(|_| MilitaryError::Corrupt("invalid stored troops"))
        };
        Ok(BattleReport {
            id: BattleId::from_uuid(self.id),
            attacker_player_id: PlayerId::from_uuid(self.attacker_player_id),
            defender_player_id: self.defender_player_id.map(PlayerId::from_uuid),
            attacker_army_id: ArmyId::from_uuid(self.attacker_army_id),
            coord: AxialCoord::new(self.q, self.r),
            occurred_at: self.occurred_at,
            seed: self.seed,
            terrain_defense_percent: i64::from(self.terrain_defense_percent),
            fortification_percent: i64::from(self.fortification_percent),
            variance_percent: i64::from(self.variance_percent),
            attacker_troops: troops(self.attacker_troops)?,
            defender_troops: troops(self.defender_troops)?,
            militia: troops(self.militia)?,
            attacker_strength: self.attacker_strength,
            defender_strength: self.defender_strength,
            attacker_wins: self.attacker_wins,
            attacker_loss_percent: i64::from(self.attacker_loss_percent),
            defender_loss_percent: i64::from(self.defender_loss_percent),
            attacker_losses: troops(self.attacker_losses)?,
            defender_losses: troops(self.defender_losses)?,
            tile_captured: self.tile_captured,
            mode: self.mode,
            ticks: i64::from(self.ticks),
            commands: self.commands,
            settlement_fell: self.settlement_fell,
            siege_breaches: i64::from(self.siege_breaches),
            plunder: serde_json::from_value(self.plunder)
                .map_err(|_| MilitaryError::Corrupt("invalid stored plunder"))?,
        })
    }
}
