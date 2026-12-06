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
use tol_core::{combat, economy, pathfinding, rules, worldgen};
use tol_model::{
    Army, ArmyId, ArmyStatus, AxialCoord, BattleId, BattleReport, PlayerId, ResourceKind,
    TerrainType, Troops, UnitKind,
};
use uuid::Uuid;

use crate::{EconomyError, EconomySnapshot, MilitaryError, WorldService};

#[derive(Debug, Clone)]
pub struct RecruitOutcome {
    pub army: Army,
    pub snapshot: EconomySnapshot,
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
            "settlement_fell, siege_breaches ",
            "FROM battles ",
            $tail
        )
    };
}

type TileFacts = (i64, i16, Option<Uuid>, Option<DateTime<Utc>>);

const MAX_RESOLVED_PER_CALL: usize = 200;

impl WorldService {
    pub async fn list_armies(&self, player_id: PlayerId) -> Result<Vec<Army>, MilitaryError> {
        self.resolve_quietly().await;
        let rows = sqlx::query_as::<_, ArmyRow>(army_select!(
            "WHERE player_id = $1 ORDER BY created_at, id"
        ))
        .bind(player_id.as_uuid())
        .fetch_all(self.pool())
        .await?;
        rows.into_iter().map(ArmyRow::into_army).collect()
    }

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
        if let Some((Some(owner), Some(until))) = target
            && owner != player_id.as_uuid()
            && until > now
        {
            return Err(MilitaryError::Protected);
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
            "SELECT id, terrain, owner_player_id, protected_until FROM world_tiles \
             WHERE world_id = $1 AND q = $2 AND r = $3 FOR UPDATE",
        )
        .bind(world.id)
        .bind(dest_q)
        .bind(dest_r)
        .fetch_optional(&mut *tx)
        .await?;
        let (tile_id, terrain, owner, protected_until) = match tile {
            Some((id, terrain, owner, protected)) => (Some(id), terrain, owner, protected),
            None => (None, 0, None, None),
        };
        if owner.is_some_and(|owner| !involved.contains(&owner)) {
            return Ok(true);
        }

        let attacker_id = PlayerId::from_uuid(attacker);
        let hostile = owner.filter(|owner| *owner != attacker);

        let Some(defender) = hostile else {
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

        if protected_until.is_some_and(|until| until > arrives_at) {
            sqlx::query(
                "UPDATE armies SET status = 'idle', dest_q = NULL, dest_r = NULL, \
                 departed_at = NULL, arrives_at = NULL, ready_at = $2 WHERE id = $1",
            )
            .bind(army_id)
            .bind(arrives_at)
            .execute(&mut *tx)
            .await?;
            self.event(
                &mut tx,
                attacker_id,
                "army.repelled",
                json!({ "army_id": army_id, "q": dest_q, "r": dest_r, "reason": "protected" }),
            )
            .await?;
            tx.commit().await?;
            return Ok(true);
        }

        let defenders = sqlx::query_as::<_, ArmyRow>(army_select!(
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
        let defender_troops = defenders
            .iter()
            .fold(Troops::default(), |total, army| total.plus(&army.troops));

        let settlement: Option<SiegeRow> = match tile_id {
            Some(id) => {
                sqlx::query_as(
                    "SELECT id, level, siege_breaches, last_breach_at FROM settlements \
                     WHERE tile_id = $1",
                )
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
            }
            None => None,
        };
        let settlement_level = settlement.as_ref().map(|row| (row.level,));
        let militia = settlement_level.map_or(Troops::default(), |(level,)| {
            Troops::new(config.militia_per_level * level, 0, 0)
        });
        let fortification_percent = settlement_level.map_or(0, |(level,)| {
            config.settlement_fortification_percent
                + config.fortification_per_level_percent * i64::from((level - 1).max(0))
        });
        let terrain_defense_percent =
            TerrainType::from_code(terrain).map_or(0, combat::terrain_defense_percent);

        let seed = combat::battle_seed(world.seed, army_id, dest, arrives_at.timestamp_millis());
        let input = combat::BattleInput {
            attacker: army.troops,
            defender: defender_troops,
            militia,
            terrain_defense_percent,
            fortification_percent,
            seed,
            variance_percent: config.variance_percent,
        };
        let outcome = combat::resolve(config, &input);

        let attacker_losses = army.troops.losses(outcome.attacker_loss_percent);
        let mut defender_losses = Troops::default();
        for defending in &defenders {
            let lost = defending.troops.losses(outcome.defender_loss_percent);
            defender_losses = defender_losses.plus(&lost);
            let remaining = defending.troops.minus(&lost);
            if remaining.is_empty() {
                sqlx::query("DELETE FROM armies WHERE id = $1")
                    .bind(defending.id.as_uuid())
                    .execute(&mut *tx)
                    .await?;
            } else {
                sqlx::query(
                    "UPDATE armies SET spearmen = $2, archers = $3, cavalry = $4 WHERE id = $1",
                )
                .bind(defending.id.as_uuid())
                .bind(remaining.spearmen)
                .bind(remaining.archers)
                .bind(remaining.cavalry)
                .execute(&mut *tx)
                .await?;
            }
        }

        let survivors = army.troops.minus(&attacker_losses);
        if survivors.is_empty() || !outcome.attacker_wins {
            sqlx::query("DELETE FROM armies WHERE id = $1")
                .bind(army_id)
                .execute(&mut *tx)
                .await?;
        } else {
            sqlx::query(
                "UPDATE armies SET spearmen = $2, archers = $3, cavalry = $4, status = 'idle', \
                 q = $5, r = $6, dest_q = NULL, dest_r = NULL, departed_at = NULL, \
                 arrives_at = NULL, ready_at = $7 WHERE id = $1",
            )
            .bind(army_id)
            .bind(survivors.spearmen)
            .bind(survivors.archers)
            .bind(survivors.cavalry)
            .bind(dest_q)
            .bind(dest_r)
            .bind(arrives_at + TimeDelta::seconds(config.battle_cooldown_seconds))
            .execute(&mut *tx)
            .await?;
        }

        let mut plunder = [0_i64; 4];
        if outcome.attacker_wins {
            plunder = self
                .plunder(&mut tx, attacker, defender, config.plunder_percent)
                .await?;
        }

        let mut settlement_fell = false;
        let mut siege_breaches = 0_i32;
        if outcome.attacker_wins
            && let Some(row) = &settlement
        {
            let recent = row.last_breach_at.is_some_and(|last| {
                arrives_at - last <= TimeDelta::seconds(config.siege_decay_seconds)
            });
            siege_breaches = if recent { row.siege_breaches } else { 0 } + 1;
            if siege_breaches >= config.siege_breaches_to_fall {
                settlement_fell = true;
            } else {
                sqlx::query(
                    "UPDATE settlements SET siege_breaches = $2, last_breach_at = $3 \
                     WHERE id = $1",
                )
                .bind(row.id)
                .bind(siege_breaches)
                .bind(arrives_at)
                .execute(&mut *tx)
                .await?;
            }
        }

        let captured =
            outcome.attacker_wins && (settlement.is_none() || settlement_fell) && tile_id.is_some();
        if captured && let Some(tile_id) = tile_id {
            sqlx::query(
                "UPDATE construction_queue SET status = 'cancelled', finished_at = $2 \
                 WHERE tile_id = $1 AND status = 'pending'",
            )
            .bind(tile_id)
            .bind(arrives_at)
            .execute(&mut *tx)
            .await?;
            sqlx::query("DELETE FROM buildings WHERE tile_id = $1")
                .bind(tile_id)
                .execute(&mut *tx)
                .await?;
            sqlx::query(
                "UPDATE territory_ownership SET released_at = $2 \
                 WHERE tile_id = $1 AND released_at IS NULL",
            )
            .bind(tile_id)
            .bind(arrives_at)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO territory_ownership (world_id, tile_id, player_id, acquired_at, \
                 claim_reason) VALUES ($1, $2, $3, $4, 'conquest')",
            )
            .bind(world.id)
            .bind(tile_id)
            .bind(attacker)
            .bind(arrives_at)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE world_tiles SET owner_player_id = $2, protected_until = NULL, \
                 explored = TRUE WHERE id = $1",
            )
            .bind(tile_id)
            .bind(attacker)
            .execute(&mut *tx)
            .await?;
        }

        let mut camp = None;
        if settlement_fell && let Some(row) = &settlement {
            camp = self
                .pitch_refugee_camp(&mut tx, row, defender, dest, arrives_at)
                .await?;
        }

        let battle_id = BattleId::new();
        sqlx::query(
            r#"
            INSERT INTO battles
                (id, world_id, attacker_player_id, defender_player_id, attacker_army_id, q, r,
                 occurred_at, seed, variance_percent, terrain_defense_percent,
                 fortification_percent, attacker_troops, defender_troops, militia,
                 attacker_strength, defender_strength, attacker_wins, attacker_loss_percent,
                 defender_loss_percent, attacker_losses, defender_losses, tile_captured, plunder,
                 settlement_fell, siege_breaches)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17,
                    $18, $19, $20, $21, $22, $23, $24, $25, $26)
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
        .execute(&mut *tx)
        .await?;

        let payload = json!({
            "battle_id": battle_id,
            "q": dest_q,
            "r": dest_r,
            "origin": { "q": origin.q, "r": origin.r },
            "attacker_wins": outcome.attacker_wins,
            "tile_captured": captured,
            "settlement_fell": settlement_fell,
            "siege_breaches": siege_breaches,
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
        if settlement_fell {
            for player in [attacker_id, PlayerId::from_uuid(defender)] {
                self.event(
                    &mut tx,
                    player,
                    "settlement.fell",
                    json!({
                        "q": dest_q,
                        "r": dest_r,
                        "battle_id": battle_id,
                        "camp": camp.map(|coord| json!({ "q": coord.q, "r": coord.r })),
                    }),
                )
                .await?;
            }
        }
        if captured {
            self.event(
                &mut tx,
                attacker_id,
                "territory.conquered",
                json!({ "q": dest_q, "r": dest_r, "from": defender }),
            )
            .await?;
        }

        tx.commit().await?;
        Ok(true)
    }

    /// A fallen capital is not the end: the survivors load the cart, pitch a
    /// tent on land they still hold (or become homeless if they hold none),
    /// and receive protection, supplies, volunteers, and bonuses.
    async fn pitch_refugee_camp(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        fallen: &SiegeRow,
        defender: Uuid,
        danger: AxialCoord,
        at: DateTime<Utc>,
    ) -> Result<Option<AxialCoord>, MilitaryError> {
        let config = self.economy();
        let refuge = &config.refuge;
        let defender_id = PlayerId::from_uuid(defender);

        let owned: Vec<(i64, i32, i32, bool)> = sqlx::query_as(
            "SELECT t.id, t.q, t.r, EXISTS (SELECT 1 FROM buildings b WHERE b.tile_id = t.id) \
             FROM world_tiles t WHERE t.world_id = $1 AND t.owner_player_id = $2 \
             ORDER BY t.q, t.r",
        )
        .bind(self.record().id)
        .bind(defender)
        .fetch_all(&mut **tx)
        .await?;
        let candidates: Vec<(AxialCoord, bool)> = owned
            .iter()
            .map(|(_, q, r, built)| (AxialCoord::new(*q, *r), *built))
            .collect();
        let camp = rules::choose_camp_tile(&candidates, danger);

        let already: Option<(Option<DateTime<Utc>>,)> =
            sqlx::query_as("SELECT refuge_until FROM players WHERE id = $1")
                .bind(defender)
                .fetch_optional(&mut **tx)
                .await?;
        let first_fall = already
            .and_then(|(until,)| until)
            .is_none_or(|until| until <= at);

        let mut new_level = 0;
        match camp {
            Some(camp) => {
                let tile_id = owned
                    .iter()
                    .find(|(_, q, r, _)| (*q, *r) == (camp.q, camp.r))
                    .map(|(id, ..)| *id)
                    .ok_or(MilitaryError::Corrupt("camp tile vanished"))?;
                sqlx::query(
                    "UPDATE construction_queue SET status = 'cancelled', finished_at = $2 \
                     WHERE tile_id = $1 AND status = 'pending'",
                )
                .bind(tile_id)
                .bind(at)
                .execute(&mut **tx)
                .await?;
                sqlx::query("DELETE FROM buildings WHERE tile_id = $1")
                    .bind(tile_id)
                    .execute(&mut **tx)
                    .await?;
                let (level,): (i32,) = sqlx::query_as(
                    "UPDATE settlements SET tile_id = $2, level = GREATEST(1, level - $3), \
                     siege_breaches = 0, last_breach_at = NULL WHERE id = $1 RETURNING level",
                )
                .bind(fallen.id)
                .bind(tile_id)
                .bind(refuge.level_drop)
                .fetch_one(&mut **tx)
                .await?;
                new_level = level;
            }
            None => {
                sqlx::query("DELETE FROM settlements WHERE id = $1")
                    .bind(fallen.id)
                    .execute(&mut **tx)
                    .await?;
            }
        }

        let mut volunteers = 0;
        if first_fall {
            let until = at + TimeDelta::hours(refuge.duration_hours);
            sqlx::query(
                "UPDATE players SET refuge_until = $2, refuge_relocations = 1 WHERE id = $1",
            )
            .bind(defender)
            .bind(until)
            .execute(&mut **tx)
            .await?;
            sqlx::query(
                "UPDATE world_tiles SET protected_until = GREATEST(COALESCE(protected_until, $3), $3) \
                 WHERE world_id = $1 AND owner_player_id = $2",
            )
            .bind(self.record().id)
            .bind(defender)
            .bind(at + TimeDelta::hours(refuge.protection_hours))
            .execute(&mut **tx)
            .await?;
            for kind in ResourceKind::ALL {
                sqlx::query(
                    "UPDATE player_resources \
                     SET amount = GREATEST(amount, LEAST(capacity, amount + $3)) \
                     WHERE player_id = $1 AND resource = $2",
                )
                .bind(defender)
                .bind(kind.code())
                .bind(refuge.care_package.get(kind))
                .execute(&mut **tx)
                .await?;
            }

            if let Some(camp) = camp {
                let military = &config.military;
                let standing = self.standing_troops(tx, defender_id).await?;
                let room =
                    military.supply_cap(new_level) - economy::army_supply(military, &standing);
                let guard = Troops::new(
                    refuge
                        .volunteers
                        .min(i32::try_from(room.max(0)).unwrap_or(0)),
                    0,
                    0,
                );
                if !guard.is_empty() {
                    volunteers = guard.spearmen;
                    sqlx::query(
                        "INSERT INTO armies (id, world_id, player_id, name, spearmen, archers, \
                         cavalry, q, r, ready_at) VALUES ($1, $2, $3, 'Refugee Guard', $4, 0, 0, \
                         $5, $6, $7)",
                    )
                    .bind(ArmyId::new().as_uuid())
                    .bind(self.record().id)
                    .bind(defender)
                    .bind(guard.spearmen)
                    .bind(camp.q)
                    .bind(camp.r)
                    .bind(at)
                    .execute(&mut **tx)
                    .await?;
                }
            }
        }

        self.event(
            tx,
            defender_id,
            "settlement.relocated",
            json!({
                "by": "fall",
                "camp": camp.map(|coord| json!({ "q": coord.q, "r": coord.r })),
                "level": new_level,
                "refuge_granted": first_fall,
                "volunteers": volunteers,
            }),
        )
        .await?;
        Ok(camp)
    }

    async fn settle_at(&self, player: Uuid, at: DateTime<Utc>) -> Result<(), MilitaryError> {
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

    async fn standing_troops(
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
}

#[derive(Debug, FromRow)]
struct SiegeRow {
    id: Uuid,
    level: i32,
    siege_breaches: i32,
    last_breach_at: Option<DateTime<Utc>>,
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
            settlement_fell: self.settlement_fell,
            siege_breaches: i64::from(self.siege_breaches),
            plunder: serde_json::from_value(self.plunder)
                .map_err(|_| MilitaryError::Corrupt("invalid stored plunder"))?,
        })
    }
}
