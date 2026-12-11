//! Provinces, sieges, occupation, capture, and recovery.
//!
//! Lifecycle (every arrow is a server-side transition validated against
//! `tol_core::territory`): scouting → conflict (a battle under a war) → siege
//! (pressure from winning battles) → occupation → capture (frontier) or
//! relief (homeland) → administration → recovery. Clients can only express
//! intents; outcomes come from battles and the clock.

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::json;
use sqlx::{FromRow, Postgres, Transaction};
use tol_config::ResourceCost;
use tol_core::{economy, province, territory as rules};
use tol_model::{
    AxialCoord, PlayerId, ProvinceStatus, ResourceKind, SiegeKind, SiegeStatus, Troops, UnitKind,
};
use uuid::Uuid;

use crate::{ConquestError, WorldService, chronicle::Entry};

macro_rules! siege_select {
    ($tail:literal) => {
        concat!(
            "SELECT s.id, s.province_id, p.center_q, p.center_r, s.target_kind, ",
            "s.attacker_player_id, s.attacker_kingdom_id, s.defender_player_id, ",
            "s.defender_kingdom_id, s.war_id, s.status, s.pressure, s.last_pressure_at, ",
            "s.started_at, s.occupation_started_at, s.occupation_ends_at, s.finished_at, ",
            "s.plundered, s.version FROM sieges s JOIN provinces p ON p.id = s.province_id ",
            $tail
        )
    };
}

/// Tiles of the province centred on `$1, $2` (hex distance <= 3).
const IN_PROVINCE: &str =
    "q BETWEEN $2 - 3 AND $2 + 3 AND r BETWEEN $3 - 3 AND $3 + 3 AND ABS((q - $2) + (r - $3)) <= 3";
const _: &str = IN_PROVINCE;

#[derive(Debug, Clone, FromRow)]
pub struct SiegeRow {
    pub id: Uuid,
    pub province_id: i64,
    pub center_q: i32,
    pub center_r: i32,
    pub target_kind: String,
    pub attacker_player_id: Uuid,
    pub attacker_kingdom_id: Option<Uuid>,
    pub defender_player_id: Uuid,
    pub defender_kingdom_id: Option<Uuid>,
    pub war_id: Uuid,
    pub status: String,
    pub pressure: i32,
    pub last_pressure_at: Option<DateTime<Utc>>,
    pub started_at: DateTime<Utc>,
    pub occupation_started_at: Option<DateTime<Utc>>,
    pub occupation_ends_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub plundered: bool,
    pub version: i64,
}

impl SiegeRow {
    #[must_use]
    pub fn center(&self) -> AxialCoord {
        AxialCoord::new(self.center_q, self.center_r)
    }

    #[must_use]
    pub fn kind(&self) -> SiegeKind {
        SiegeKind::parse(&self.target_kind).unwrap_or(SiegeKind::Province)
    }

    #[must_use]
    pub fn state(&self) -> SiegeStatus {
        SiegeStatus::parse(&self.status).unwrap_or(SiegeStatus::Lifted)
    }
}

#[derive(Debug, Clone)]
pub struct ProvinceView {
    pub center: AxialCoord,
    pub status: ProvinceStatus,
    pub controller: Option<Uuid>,
    pub kingdom: Option<Uuid>,
    pub governor: Option<Uuid>,
    pub previous_controller: Option<Uuid>,
    pub restitution_player: Option<Uuid>,
    pub restitution_until: Option<DateTime<Utc>>,
    pub strategic_value: i32,
    /// Owned tiles per player.
    pub owners: Vec<(Uuid, i64)>,
    pub siege: Option<SiegeRow>,
}

#[derive(Debug, Clone)]
pub struct HomelandView {
    pub tiles: Vec<AxialCoord>,
    pub shield_until: Option<DateTime<Utc>>,
    pub occupation: Option<SiegeRow>,
}

#[derive(Debug, Clone, Default)]
pub struct ReconcileReport {
    pub repairs: Vec<String>,
    pub sieges_completed: usize,
}

#[derive(Debug, FromRow)]
struct StateRow {
    status: String,
    controller_player_id: Option<Uuid>,
    kingdom_id: Option<Uuid>,
    governor_player_id: Option<Uuid>,
    previous_controller_player_id: Option<Uuid>,
    restitution_player_id: Option<Uuid>,
    restitution_until: Option<DateTime<Utc>>,
    strategic_value: i32,
}

impl WorldService {
    pub(crate) async fn ensure_province(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        center: AxialCoord,
    ) -> Result<i64, sqlx::Error> {
        sqlx::query(
            "INSERT INTO provinces (world_id, center_q, center_r) VALUES ($1, $2, $3) \
             ON CONFLICT (world_id, center_q, center_r) DO NOTHING",
        )
        .bind(self.record().id)
        .bind(center.q)
        .bind(center.r)
        .execute(&mut **tx)
        .await?;
        let (id,): (i64,) = sqlx::query_as(
            "SELECT id FROM provinces WHERE world_id = $1 AND center_q = $2 AND center_r = $3",
        )
        .bind(self.record().id)
        .bind(center.q)
        .bind(center.r)
        .fetch_one(&mut **tx)
        .await?;
        sqlx::query("INSERT INTO province_state (province_id) VALUES ($1) ON CONFLICT DO NOTHING")
            .bind(id)
            .execute(&mut **tx)
            .await?;
        Ok(id)
    }

    /// Move a province along its state machine. Illegal jumps are ignored (and
    /// logged) rather than failing a player's action, so a stale status can
    /// never block gameplay; reconciliation repairs drift.
    pub(crate) async fn advance_province(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        province_id: i64,
        to: ProvinceStatus,
    ) -> Result<(), sqlx::Error> {
        let (from,): (String,) =
            sqlx::query_as("SELECT status FROM province_state WHERE province_id = $1 FOR UPDATE")
                .bind(province_id)
                .fetch_one(&mut **tx)
                .await?;
        let from = ProvinceStatus::parse(&from).unwrap_or(ProvinceStatus::Unclaimed);
        if from == to {
            return Ok(());
        }
        if !rules::province_transition_allowed(from, to) {
            tracing::warn!(
                province_id,
                ?from,
                ?to,
                "ignored illegal province transition"
            );
            return Ok(());
        }
        sqlx::query(
            "UPDATE province_state SET status = $2, updated_at = $3, version = version + 1 \
             WHERE province_id = $1",
        )
        .bind(province_id)
        .bind(to.as_str())
        .bind(self.now())
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    pub(crate) async fn kingdom_of(
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
    ) -> Result<Option<Uuid>, sqlx::Error> {
        let row: Option<(Uuid,)> =
            sqlx::query_as("SELECT kingdom_id FROM kingdom_members WHERE player_id = $1")
                .bind(player)
                .fetch_optional(&mut **tx)
                .await?;
        Ok(row.map(|(id,)| id))
    }

    /// Called whenever a player gains frontier or homeland tiles by founding or
    /// claiming: keeps the province record, controller, and history current.
    pub(crate) async fn note_claim(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        coord: AxialCoord,
        player: Uuid,
        homeland: bool,
    ) -> Result<(), sqlx::Error> {
        let center = province::province_of(coord);
        let province_id = self.ensure_province(tx, center).await?;
        let kingdom = Self::kingdom_of(tx, player).await?;
        sqlx::query(
            "UPDATE province_state SET \
               controller_player_id = COALESCE(controller_player_id, $2), \
               kingdom_id = CASE WHEN controller_player_id IS NULL THEN $3 ELSE kingdom_id END \
             WHERE province_id = $1",
        )
        .bind(province_id)
        .bind(player)
        .bind(kingdom)
        .execute(&mut **tx)
        .await?;
        if kingdom.is_some() {
            sqlx::query(
                "UPDATE world_tiles SET kingdom_id = $2 WHERE world_id = $1 AND q = $3 AND r = $4",
            )
            .bind(self.record().id)
            .bind(kingdom)
            .bind(coord.q)
            .bind(coord.r)
            .execute(&mut **tx)
            .await?;
        }
        self.advance_province(
            tx,
            province_id,
            if homeland {
                ProvinceStatus::Settled
            } else {
                ProvinceStatus::Claimed
            },
        )
        .await?;
        self.chronicle(
            tx,
            Entry {
                kind: if homeland {
                    "homeland_founded"
                } else {
                    "territory_claimed"
                },
                key: format!(
                    "claim:{}:{}:{}:{}",
                    player,
                    coord.q,
                    coord.r,
                    self.now().timestamp_micros()
                ),
                province: Some(province_id),
                tile: Some(coord),
                actor: Some(player),
                to: Some(player),
                to_kingdom: kingdom,
                payload: json!({ "homeland": homeland }),
                ..Entry::default()
            },
        )
        .await?;
        Ok(())
    }

    /// Record intel when a player's army reaches or passes a province.
    pub(crate) async fn note_intel(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
        at_tile: AxialCoord,
        at: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        let center = province::province_of(at_tile);
        let province_id = self.ensure_province(tx, center).await?;
        let owners: Vec<(Uuid, i64)> = sqlx::query_as(
            "SELECT owner_player_id, count(*) FROM world_tiles \
             WHERE world_id = $1 AND owner_player_id IS NOT NULL \
               AND q BETWEEN $2 - 3 AND $2 + 3 AND r BETWEEN $3 - 3 AND $3 + 3 \
               AND ABS((q - $2) + (r - $3)) <= 3 \
             GROUP BY owner_player_id ORDER BY owner_player_id",
        )
        .bind(self.record().id)
        .bind(center.q)
        .bind(center.r)
        .fetch_all(&mut **tx)
        .await?;
        sqlx::query(
            "INSERT INTO province_intel (player_id, province_id, scouted_at, snapshot) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (player_id, province_id) DO UPDATE \
             SET scouted_at = EXCLUDED.scouted_at, snapshot = EXCLUDED.snapshot",
        )
        .bind(player)
        .bind(province_id)
        .bind(at)
        .bind(json!({ "owners": owners }))
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// Manual scouting: needs an own army within two hexes of the province.
    pub async fn scout_province(
        &self,
        player: PlayerId,
        center: AxialCoord,
    ) -> Result<(), ConquestError> {
        let center = self.valid_province(center)?;
        let mut tx = self.pool().begin().await?;
        let near: (i64,) = sqlx::query_as(
            "SELECT count(*) FROM armies WHERE player_id = $1 AND world_id = $2 \
               AND q BETWEEN $3 - 5 AND $3 + 5 AND r BETWEEN $4 - 5 AND $4 + 5 \
               AND ABS((q - $3) + (r - $4)) <= 5",
        )
        .bind(player.as_uuid())
        .bind(self.record().id)
        .bind(center.q)
        .bind(center.r)
        .fetch_one(&mut *tx)
        .await?;
        if near.0 == 0 {
            return Err(ConquestError::NoArmyPresent);
        }
        self.note_intel(&mut tx, player.as_uuid(), center, self.now())
            .await?;
        tx.commit().await?;
        Ok(())
    }

    fn valid_province(&self, center: AxialCoord) -> Result<AxialCoord, ConquestError> {
        // Edge provinces may have their centre outside the map; they are still real.
        let sane = center.q.abs() <= 100_000 && center.r.abs() <= 100_000;
        if province::province_of(center) != center || !sane {
            return Err(ConquestError::InvalidProvince);
        }
        Ok(center)
    }

    /// Begin (or refuse to begin) a siege of a province or a homeland.
    pub async fn start_siege(
        &self,
        attacker: PlayerId,
        center: AxialCoord,
        kind: SiegeKind,
        target: Option<PlayerId>,
    ) -> Result<SiegeRow, ConquestError> {
        self.complete_due_sieges().await.ok();
        let center = self.valid_province(center)?;
        let config = &self.economy().territory;
        let now = self.now();
        let attacker_id = attacker.as_uuid();
        let mut tx = self.pool().begin().await?;

        let has_settlement: Option<(Uuid,)> =
            sqlx::query_as("SELECT id FROM settlements WHERE player_id = $1")
                .bind(attacker_id)
                .fetch_optional(&mut *tx)
                .await?;
        if has_settlement.is_none() {
            return Err(ConquestError::NoSettlement);
        }
        let province_id = self.ensure_province(&mut tx, center).await?;

        let holders: Vec<(Uuid, String, Option<DateTime<Utc>>)> = sqlx::query_as(
            "SELECT owner_player_id, tile_class, protected_until FROM world_tiles \
             WHERE world_id = $1 AND owner_player_id IS NOT NULL AND owner_player_id <> $4 \
               AND q BETWEEN $2 - 3 AND $2 + 3 AND r BETWEEN $3 - 3 AND $3 + 3 \
               AND ABS((q - $2) + (r - $3)) <= 3 \
               AND tile_class = $5",
        )
        .bind(self.record().id)
        .bind(center.q)
        .bind(center.r)
        .bind(attacker_id)
        .bind(match kind {
            SiegeKind::Province => "frontier",
            SiegeKind::Homeland => "homeland",
        })
        .fetch_all(&mut *tx)
        .await?;
        if holders.is_empty() {
            return Err(ConquestError::NothingToSiege);
        }
        let mut candidates: Vec<Uuid> = holders.iter().map(|(owner, ..)| *owner).collect();
        candidates.sort();
        candidates.dedup();
        let defender = match target {
            Some(target) if candidates.contains(&target.as_uuid()) => target.as_uuid(),
            Some(_) => return Err(ConquestError::NothingToSiege),
            None if candidates.len() == 1 => candidates[0],
            None => return Err(ConquestError::AmbiguousTarget),
        };

        let attacker_kingdom = Self::kingdom_of(&mut tx, attacker_id).await?;
        let defender_kingdom = Self::kingdom_of(&mut tx, defender).await?;
        if attacker_kingdom.is_some() && attacker_kingdom == defender_kingdom {
            return Err(ConquestError::SameKingdom);
        }
        let war = self
            .war_between(&mut tx, attacker_id, defender, now)
            .await?
            .ok_or(ConquestError::NoWar)?;

        let intel: Option<(DateTime<Utc>,)> = sqlx::query_as(
            "SELECT scouted_at FROM province_intel WHERE player_id = $1 AND province_id = $2",
        )
        .bind(attacker_id)
        .bind(province_id)
        .fetch_optional(&mut *tx)
        .await?;
        if !intel.is_some_and(|(at,)| now - at <= TimeDelta::hours(config.intel_valid_hours)) {
            return Err(ConquestError::NoIntel);
        }

        let (present,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM armies WHERE player_id = $1 AND world_id = $2 AND status = 'idle' \
               AND q BETWEEN $3 - 3 AND $3 + 3 AND r BETWEEN $4 - 3 AND $4 + 3 \
               AND ABS((q - $3) + (r - $4)) <= 3",
        )
        .bind(attacker_id)
        .bind(self.record().id)
        .bind(center.q)
        .bind(center.r)
        .fetch_one(&mut *tx)
        .await?;
        if present == 0 {
            return Err(ConquestError::NoArmyPresent);
        }

        let unprotected = holders
            .iter()
            .any(|(owner, _, until)| *owner == defender && until.is_none_or(|until| until <= now));
        if !unprotected {
            return Err(ConquestError::TargetProtected);
        }
        if kind == SiegeKind::Homeland {
            let (shield,): (Option<DateTime<Utc>>,) =
                sqlx::query_as("SELECT homeland_shield_until FROM players WHERE id = $1")
                    .bind(defender)
                    .fetch_one(&mut *tx)
                    .await?;
            if shield.is_some_and(|until| until > now) {
                return Err(ConquestError::HomelandShielded);
            }
            let (recent,): (i64,) = sqlx::query_as(
                "SELECT count(*) FROM sieges WHERE attacker_player_id = $1 \
                 AND defender_player_id = $2 AND target_kind = 'homeland' \
                 AND occupation_started_at > $3",
            )
            .bind(attacker_id)
            .bind(defender)
            .bind(now - TimeDelta::hours(config.homeland_pair_cooldown_hours))
            .fetch_one(&mut *tx)
            .await?;
            if recent > 0 {
                return Err(ConquestError::HomelandCooldown);
            }
        }

        let id = Uuid::now_v7();
        let inserted = sqlx::query(
            "INSERT INTO sieges (id, world_id, province_id, target_kind, attacker_player_id, \
             attacker_kingdom_id, defender_player_id, defender_kingdom_id, war_id, started_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(id)
        .bind(self.record().id)
        .bind(province_id)
        .bind(kind.as_str())
        .bind(attacker_id)
        .bind(attacker_kingdom)
        .bind(defender)
        .bind(defender_kingdom)
        .bind(war)
        .bind(now)
        .execute(&mut *tx)
        .await;
        match inserted {
            Ok(_) => {}
            Err(error)
                if error
                    .as_database_error()
                    .and_then(|database| database.code())
                    .is_some_and(|code| code == "23505") =>
            {
                return Err(ConquestError::AlreadyUnderSiege);
            }
            Err(error) => return Err(error.into()),
        }
        self.advance_province(&mut tx, province_id, ProvinceStatus::UnderSiege)
            .await?;
        self.chronicle(
            &mut tx,
            Entry {
                kind: "siege_started",
                key: format!("siege:{id}:started"),
                province: Some(province_id),
                tile: Some(center),
                actor: Some(attacker_id),
                actor_kingdom: attacker_kingdom,
                from: Some(defender),
                from_kingdom: defender_kingdom,
                payload: json!({ "siege_id": id, "kind": kind.as_str() }),
                ..Entry::default()
            },
        )
        .await?;
        let row = sqlx::query_as::<_, SiegeRow>(siege_select!("WHERE s.id = $1"))
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(row)
    }

    /// Called from battle resolution, inside its transaction. Returns whether
    /// the winner may plunder (a homeland yields plunder once per occupation).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn apply_battle_to_siege(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        arriving: Uuid,
        opponent: Uuid,
        dest: AxialCoord,
        arriving_wins: bool,
        homeland_tile: bool,
        at: DateTime<Utc>,
    ) -> Result<(bool, Option<Uuid>), ConquestError> {
        let config = &self.economy().territory;
        let center = province::province_of(dest);
        let siege = sqlx::query_as::<_, SiegeRow>(siege_select!(
            "WHERE s.world_id = $1 AND s.status IN ('siege', 'occupied') \
             AND p.center_q = $2 AND p.center_r = $3 \
             AND ((s.attacker_player_id = $4 AND s.defender_player_id = $5) \
               OR (s.attacker_player_id = $5 AND s.defender_player_id = $4)) \
             FOR UPDATE OF s"
        ))
        .bind(self.record().id)
        .bind(center.q)
        .bind(center.r)
        .bind(arriving)
        .bind(opponent)
        .fetch_optional(&mut **tx)
        .await?;

        let Some(siege) = siege else {
            return Ok((!homeland_tile, None));
        };
        let besieger_arrived = siege.attacker_player_id == arriving;
        let besieger_won = if besieger_arrived {
            arriving_wins
        } else {
            !arriving_wins
        };
        let loser = if besieger_won {
            siege.defender_player_id
        } else {
            siege.attacker_player_id
        };
        self.add_exhaustion(tx, loser, config.exhaustion_per_battle_lost, at)
            .await?;

        let mut plunder = !homeland_tile;
        if besieger_won {
            match siege.state() {
                SiegeStatus::Siege => {
                    let pressure = rules::decayed_pressure(
                        siege.pressure,
                        siege.last_pressure_at,
                        at,
                        config.pressure_decay_seconds,
                    ) + 1;
                    let exhaustion = self.exhaustion_of(tx, siege.defender_player_id, at).await?;
                    let needed = rules::required_pressure(config, exhaustion);
                    if pressure >= needed {
                        let homeland = siege.kind() == SiegeKind::Homeland;
                        let ends = rules::occupation_end(config, at, homeland);
                        let changed = sqlx::query(
                            "UPDATE sieges SET status = 'occupied', pressure = $2, \
                             last_pressure_at = $3, occupation_started_at = $3, \
                             occupation_ends_at = $4, version = version + 1 \
                             WHERE id = $1 AND status = 'siege' AND version = $5",
                        )
                        .bind(siege.id)
                        .bind(pressure)
                        .bind(at)
                        .bind(ends)
                        .bind(siege.version)
                        .execute(&mut **tx)
                        .await?
                        .rows_affected();
                        if changed == 1 {
                            self.advance_province(tx, siege.province_id, ProvinceStatus::Occupied)
                                .await?;
                            self.chronicle(
                                tx,
                                Entry {
                                    kind: if homeland {
                                        "homeland_occupied"
                                    } else {
                                        "occupation_started"
                                    },
                                    key: format!("siege:{}:occupied", siege.id),
                                    province: Some(siege.province_id),
                                    tile: Some(siege.center()),
                                    actor: Some(siege.attacker_player_id),
                                    actor_kingdom: siege.attacker_kingdom_id,
                                    from: Some(siege.defender_player_id),
                                    from_kingdom: siege.defender_kingdom_id,
                                    payload: json!({ "siege_id": siege.id, "ends_at": ends }),
                                    at: Some(at),
                                    ..Entry::default()
                                },
                            )
                            .await?;
                        }
                    } else {
                        sqlx::query(
                            "UPDATE sieges SET pressure = $2, last_pressure_at = $3, \
                             version = version + 1 WHERE id = $1 AND status = 'siege'",
                        )
                        .bind(siege.id)
                        .bind(pressure)
                        .bind(at)
                        .execute(&mut **tx)
                        .await?;
                    }
                    if homeland_tile {
                        plunder = false;
                    }
                }
                SiegeStatus::Occupied if homeland_tile => {
                    plunder = !siege.plundered;
                    if plunder {
                        sqlx::query("UPDATE sieges SET plundered = TRUE WHERE id = $1")
                            .bind(siege.id)
                            .execute(&mut **tx)
                            .await?;
                    }
                }
                _ => {}
            }
        } else if siege.state() == SiegeStatus::Occupied {
            // The occupier was beaten on the ground it holds: the land is freed.
            sqlx::query(
                "UPDATE sieges SET status = 'liberated', finished_at = $2, version = version + 1 \
                 WHERE id = $1 AND status = 'occupied'",
            )
            .bind(siege.id)
            .bind(at)
            .execute(&mut **tx)
            .await?;
            self.advance_province(tx, siege.province_id, ProvinceStatus::Liberated)
                .await?;
            self.chronicle(
                tx,
                Entry {
                    kind: "province_liberated",
                    key: format!("siege:{}:liberated", siege.id),
                    province: Some(siege.province_id),
                    tile: Some(siege.center()),
                    actor: Some(siege.defender_player_id),
                    actor_kingdom: siege.defender_kingdom_id,
                    from: Some(siege.attacker_player_id),
                    from_kingdom: siege.attacker_kingdom_id,
                    payload: json!({ "siege_id": siege.id }),
                    at: Some(at),
                    ..Entry::default()
                },
            )
            .await?;
        } else {
            sqlx::query(
                "UPDATE sieges SET pressure = GREATEST(0, pressure - 1), version = version + 1 \
                 WHERE id = $1 AND status = 'siege'",
            )
            .bind(siege.id)
            .execute(&mut **tx)
            .await?;
        }
        Ok((plunder, Some(siege.id)))
    }

    /// Complete every occupation whose time has come. Idempotent and safe to
    /// run from any number of tasks, the scheduler, or lazily from reads.
    pub async fn complete_due_sieges(&self) -> Result<usize, ConquestError> {
        let due: Vec<(Uuid,)> = sqlx::query_as(
            "SELECT id FROM sieges WHERE world_id = $1 AND status = 'occupied' \
             AND occupation_ends_at <= $2 ORDER BY occupation_ends_at, id LIMIT 50",
        )
        .bind(self.record().id)
        .bind(self.now())
        .fetch_all(self.pool())
        .await?;
        let mut done = 0;
        for (id,) in due {
            if self.complete_siege(id).await? {
                done += 1;
            }
        }
        Ok(done)
    }

    async fn complete_siege(&self, siege_id: Uuid) -> Result<bool, ConquestError> {
        let config = &self.economy().territory;
        let now = self.now();
        let Some(peek) = sqlx::query_as::<_, SiegeRow>(siege_select!("WHERE s.id = $1"))
            .bind(siege_id)
            .fetch_optional(self.pool())
            .await?
        else {
            return Ok(false);
        };

        // Bring both economies up to the occupation's end so construction that
        // finished before then is built, not cancelled.
        for player in [peek.defender_player_id, peek.attacker_player_id] {
            self.settle_at(player, peek.occupation_ends_at.unwrap_or(now))
                .await
                .map_err(|_| ConquestError::Corrupt("economy settle failed"))?;
        }

        let mut tx = self.pool().begin().await?;
        let mut players = vec![peek.attacker_player_id, peek.defender_player_id];
        players.sort();
        sqlx::query(
            "SELECT 1 FROM player_resources WHERE player_id = ANY($1) \
             ORDER BY player_id, resource FOR UPDATE",
        )
        .bind(&players)
        .fetch_all(&mut *tx)
        .await?;
        let Some(siege) = sqlx::query_as::<_, SiegeRow>(siege_select!(
            "WHERE s.id = $1 AND s.status = 'occupied' AND s.occupation_ends_at <= $2 \
             FOR UPDATE OF s"
        ))
        .bind(siege_id)
        .bind(now)
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(false);
        };
        let at = siege.occupation_ends_at.unwrap_or(now);
        let center = siege.center();
        debug_assert!(rules::siege_transition_allowed(
            SiegeStatus::Occupied,
            SiegeStatus::Captured
        ));

        let (present,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM armies WHERE world_id = $1 AND status = 'idle' \
               AND (player_id = $2 OR player_id IN (SELECT player_id FROM kingdom_members \
                    WHERE kingdom_id = $3)) \
               AND q BETWEEN $4 - 3 AND $4 + 3 AND r BETWEEN $5 - 3 AND $5 + 3 \
               AND ABS((q - $4) + (r - $5)) <= 3",
        )
        .bind(self.record().id)
        .bind(siege.attacker_player_id)
        .bind(siege.attacker_kingdom_id)
        .bind(center.q)
        .bind(center.r)
        .fetch_one(&mut *tx)
        .await?;

        if present == 0 {
            sqlx::query(
                "UPDATE sieges SET status = 'lifted', finished_at = $2, version = version + 1 \
                 WHERE id = $1 AND status = 'occupied'",
            )
            .bind(siege.id)
            .bind(at)
            .execute(&mut *tx)
            .await?;
            self.advance_province(&mut tx, siege.province_id, ProvinceStatus::Liberated)
                .await?;
            self.chronicle(
                &mut tx,
                Entry {
                    kind: "siege_lifted",
                    key: format!("siege:{}:lifted", siege.id),
                    province: Some(siege.province_id),
                    tile: Some(center),
                    actor: Some(siege.attacker_player_id),
                    from: Some(siege.defender_player_id),
                    at: Some(at),
                    ..Entry::default()
                },
            )
            .await?;
            tx.commit().await?;
            return Ok(true);
        }

        if siege.kind() == SiegeKind::Homeland {
            sqlx::query(
                "UPDATE sieges SET status = 'relieved', finished_at = $2, version = version + 1 \
                 WHERE id = $1 AND status = 'occupied'",
            )
            .bind(siege.id)
            .bind(at)
            .execute(&mut *tx)
            .await?;
            sqlx::query("UPDATE players SET homeland_shield_until = $2 WHERE id = $1")
                .bind(siege.defender_player_id)
                .bind(at + TimeDelta::hours(config.homeland_shield_hours))
                .execute(&mut *tx)
                .await?;
            self.advance_province(&mut tx, siege.province_id, ProvinceStatus::Settled)
                .await?;
            self.grant_refuge(&mut tx, siege.defender_player_id, at, false)
                .await?;
            self.chronicle(
                &mut tx,
                Entry {
                    kind: "homeland_relieved",
                    key: format!("siege:{}:relieved", siege.id),
                    province: Some(siege.province_id),
                    tile: Some(center),
                    actor: Some(siege.attacker_player_id),
                    from: Some(siege.defender_player_id),
                    at: Some(at),
                    ..Entry::default()
                },
            )
            .await?;
            tx.commit().await?;
            return Ok(true);
        }

        let captured = self.capture_province(&mut tx, &siege, at).await?;
        if captured == 0 {
            sqlx::query(
                "UPDATE sieges SET status = 'lifted', finished_at = $2, version = version + 1 \
                 WHERE id = $1 AND status = 'occupied'",
            )
            .bind(siege.id)
            .bind(at)
            .execute(&mut *tx)
            .await?;
            self.advance_province(&mut tx, siege.province_id, ProvinceStatus::Liberated)
                .await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    /// Transfer the defender's eligible frontier tiles to the captor in one
    /// transaction, keeping buildings and history. Returns tiles captured.
    async fn capture_province(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        siege: &SiegeRow,
        at: DateTime<Utc>,
    ) -> Result<usize, ConquestError> {
        let config = &self.economy().territory;
        let center = siege.center();
        let world = self.record().id;
        let (captor, defender) = (siege.attacker_player_id, siege.defender_player_id);

        let tiles: Vec<(i64, i32, i32)> = sqlx::query_as(
            "SELECT id, q, r FROM world_tiles WHERE world_id = $1 AND owner_player_id = $6 \
               AND tile_class = 'frontier' AND (protected_until IS NULL OR protected_until <= $7) \
               AND q BETWEEN $2 - 3 AND $2 + 3 AND r BETWEEN $3 - 3 AND $3 + 3 \
               AND ABS((q - $2) + (r - $3)) <= 3 \
             ORDER BY q, r FOR UPDATE",
        )
        .bind(world)
        .bind(center.q)
        .bind(center.r)
        .bind(0_i32)
        .bind(0_i32)
        .bind(defender)
        .bind(at)
        .fetch_all(&mut **tx)
        .await?;
        if tiles.is_empty() {
            return Ok(0);
        }

        let captor_settlement: Option<(Uuid,)> =
            sqlx::query_as("SELECT id FROM settlements WHERE player_id = $1")
                .bind(captor)
                .fetch_optional(&mut **tx)
                .await?;
        let (captor_settlement,) = captor_settlement.ok_or(ConquestError::NoSettlement)?;

        for (tile_id, _, _) in &tiles {
            let pending: Vec<(Uuid, serde_json::Value)> = sqlx::query_as(
                "SELECT id, cost FROM construction_queue WHERE tile_id = $1 AND status = 'pending'",
            )
            .bind(tile_id)
            .fetch_all(&mut **tx)
            .await?;
            for (item, cost) in pending {
                let cost: ResourceCost = serde_json::from_value(cost).unwrap_or_default();
                self.refund(tx, defender, &cost, "construction cancelled by conquest")
                    .await?;
                sqlx::query(
                    "UPDATE construction_queue SET status = 'cancelled', finished_at = $2 \
                     WHERE id = $1 AND status = 'pending'",
                )
                .bind(item)
                .bind(at)
                .execute(&mut **tx)
                .await?;
            }
            sqlx::query(
                "UPDATE buildings SET player_id = $2, settlement_id = $3, condition = 'damaged', \
                 damaged_since = $5, captured_from = $4, captured_at = $5 WHERE tile_id = $1",
            )
            .bind(tile_id)
            .bind(captor)
            .bind(captor_settlement)
            .bind(defender)
            .bind(at)
            .execute(&mut **tx)
            .await?;
            sqlx::query(
                "UPDATE territory_ownership SET released_at = $2 \
                 WHERE tile_id = $1 AND released_at IS NULL",
            )
            .bind(tile_id)
            .bind(at)
            .execute(&mut **tx)
            .await?;
            sqlx::query(
                "INSERT INTO territory_ownership (world_id, tile_id, player_id, acquired_at, \
                 claim_reason) VALUES ($1, $2, $3, $4, 'conquest')",
            )
            .bind(world)
            .bind(tile_id)
            .bind(captor)
            .bind(at)
            .execute(&mut **tx)
            .await?;
            sqlx::query(
                "UPDATE world_tiles SET owner_player_id = $2, kingdom_id = $3, \
                 protected_until = NULL, explored = TRUE WHERE id = $1",
            )
            .bind(tile_id)
            .bind(captor)
            .bind(siege.attacker_kingdom_id)
            .execute(&mut **tx)
            .await?;
        }

        let home: Option<(i32, i32)> = sqlx::query_as(
            "SELECT t.q, t.r FROM settlements s JOIN world_tiles t ON t.id = s.tile_id \
             WHERE s.player_id = $1",
        )
        .bind(defender)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some((hq, hr)) = home {
            sqlx::query(
                "UPDATE armies SET q = $4, r = $5 WHERE player_id = $1 AND world_id = $6 \
                   AND status = 'idle' \
                   AND q BETWEEN $2 - 3 AND $2 + 3 AND r BETWEEN $3 - 3 AND $3 + 3 \
                   AND ABS((q - $2) + (r - $3)) <= 3",
            )
            .bind(defender)
            .bind(center.q)
            .bind(center.r)
            .bind(hq)
            .bind(hr)
            .bind(world)
            .execute(&mut **tx)
            .await?;
        }

        sqlx::query(
            "UPDATE sieges SET status = 'captured', finished_at = $2, version = version + 1 \
             WHERE id = $1 AND status = 'occupied'",
        )
        .bind(siege.id)
        .bind(at)
        .execute(&mut **tx)
        .await?;
        sqlx::query(
            "UPDATE province_state SET previous_controller_player_id = controller_player_id, \
             controller_player_id = $2, kingdom_id = $3, governor_player_id = NULL, \
             restitution_player_id = $4, restitution_until = $5 WHERE province_id = $1",
        )
        .bind(siege.province_id)
        .bind(captor)
        .bind(siege.attacker_kingdom_id)
        .bind(defender)
        .bind(at + TimeDelta::hours(config.restitution_hours))
        .execute(&mut **tx)
        .await?;
        self.advance_province(tx, siege.province_id, ProvinceStatus::Captured)
            .await?;

        self.add_exhaustion(tx, defender, config.exhaustion_per_province_lost, at)
            .await?;
        self.grant_refuge(tx, defender, at, true).await?;
        self.chronicle(
            tx,
            Entry {
                kind: "province_captured",
                key: format!("siege:{}:captured", siege.id),
                province: Some(siege.province_id),
                tile: Some(center),
                actor: Some(captor),
                actor_kingdom: siege.attacker_kingdom_id,
                from: Some(defender),
                from_kingdom: siege.defender_kingdom_id,
                to: Some(captor),
                to_kingdom: siege.attacker_kingdom_id,
                payload: json!({ "siege_id": siege.id, "tiles": tiles.len() }),
                at: Some(at),
            },
        )
        .await?;
        Ok(tiles.len())
    }

    /// Add resources to a player's stockpile without exceeding capacity.
    pub(crate) async fn credit(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
        amount: &ResourceCost,
    ) -> Result<(), sqlx::Error> {
        for kind in ResourceKind::ALL {
            let value = amount.get(kind);
            if value <= 0 {
                continue;
            }
            sqlx::query(
                "UPDATE player_resources \
                 SET amount = GREATEST(amount, LEAST(capacity, amount + $3)) \
                 WHERE player_id = $1 AND resource = $2",
            )
            .bind(player)
            .bind(kind.code())
            .bind(value)
            .execute(&mut **tx)
            .await?;
        }
        Ok(())
    }

    /// Return resources that are legitimately owed to a player. Whatever does
    /// not fit in storage is parked in `resource_claims` instead of being lost;
    /// the player collects it when there is room.
    pub(crate) async fn refund(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
        amount: &ResourceCost,
        reason: &str,
    ) -> Result<(), sqlx::Error> {
        for kind in ResourceKind::ALL {
            let value = amount.get(kind);
            if value <= 0 {
                continue;
            }
            let row: Option<(i64, i64)> = sqlx::query_as(
                "SELECT amount, capacity FROM player_resources \
                 WHERE player_id = $1 AND resource = $2 FOR UPDATE",
            )
            .bind(player)
            .bind(kind.code())
            .fetch_optional(&mut **tx)
            .await?;
            let (have, capacity) = row.unwrap_or((0, 0));
            let stored = value.min((capacity - have).max(0));
            if stored > 0 {
                sqlx::query(
                    "UPDATE player_resources SET amount = amount + $3 \
                     WHERE player_id = $1 AND resource = $2",
                )
                .bind(player)
                .bind(kind.code())
                .bind(stored)
                .execute(&mut **tx)
                .await?;
            }
            if value > stored {
                sqlx::query(
                    "INSERT INTO resource_claims (world_id, player_id, resource, amount, reason, \
                     created_at) VALUES ($1, $2, $3, $4, $5, $6)",
                )
                .bind(self.record().id)
                .bind(player)
                .bind(kind.code())
                .bind(value - stored)
                .bind(reason)
                .bind(self.now())
                .execute(&mut **tx)
                .await?;
            }
        }
        Ok(())
    }

    /// Comeback help after a real loss: protection, supplies, volunteers, and
    /// bonuses for a limited time. Never renewed while one is still active.
    pub(crate) async fn grant_refuge(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
        at: DateTime<Utc>,
        protect_tiles: bool,
    ) -> Result<bool, sqlx::Error> {
        let refuge = &self.economy().refuge;
        let (until,): (Option<DateTime<Utc>>,) =
            sqlx::query_as("SELECT refuge_until FROM players WHERE id = $1")
                .bind(player)
                .fetch_one(&mut **tx)
                .await?;
        if until.is_some_and(|until| until > at) {
            return Ok(false);
        }
        sqlx::query("UPDATE players SET refuge_until = $2, refuge_relocations = 0 WHERE id = $1")
            .bind(player)
            .bind(at + TimeDelta::hours(refuge.duration_hours))
            .execute(&mut **tx)
            .await?;
        if protect_tiles {
            sqlx::query(
                "UPDATE world_tiles SET protected_until = GREATEST(COALESCE(protected_until, $3), $3) \
                 WHERE world_id = $1 AND owner_player_id = $2",
            )
            .bind(self.record().id)
            .bind(player)
            .bind(at + TimeDelta::hours(refuge.protection_hours))
            .execute(&mut **tx)
            .await?;
        }
        self.credit(tx, player, &refuge.care_package).await?;

        let home: Option<(i32, i32, i32)> = sqlx::query_as(
            "SELECT t.q, t.r, s.level FROM settlements s JOIN world_tiles t ON t.id = s.tile_id \
             WHERE s.player_id = $1",
        )
        .bind(player)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some((q, r, level)) = home {
            let military = &self.economy().military;
            let (spearmen, archers, cavalry): (i64, i64, i64) = sqlx::query_as(
                "SELECT COALESCE(SUM(spearmen), 0)::BIGINT, COALESCE(SUM(archers), 0)::BIGINT, \
                 COALESCE(SUM(cavalry), 0)::BIGINT FROM armies WHERE player_id = $1",
            )
            .bind(player)
            .fetch_one(&mut **tx)
            .await?;
            let clamp = |value: i64| i32::try_from(value).unwrap_or(i32::MAX);
            let standing = Troops::new(clamp(spearmen), clamp(archers), clamp(cavalry));
            let room = military.supply_cap(level) - economy::army_supply(military, &standing);
            let guard = refuge
                .volunteers
                .min(i32::try_from(room.max(0)).unwrap_or(0));
            if guard > 0 {
                sqlx::query(
                    "INSERT INTO armies (id, world_id, player_id, name, spearmen, archers, \
                     cavalry, q, r, ready_at) VALUES ($1, $2, $3, 'Refugee Guard', $4, 0, 0, \
                     $5, $6, $7)",
                )
                .bind(Uuid::now_v7())
                .bind(self.record().id)
                .bind(player)
                .bind(guard)
                .bind(q)
                .bind(r)
                .bind(at)
                .execute(&mut **tx)
                .await?;
            }
        }
        sqlx::query(
            "INSERT INTO game_events (world_id, player_id, event_type, payload) \
             VALUES ($1, $2, 'refuge.granted', $3)",
        )
        .bind(self.record().id)
        .bind(player)
        .bind(json!({ "until": at + TimeDelta::hours(refuge.duration_hours) }))
        .execute(&mut **tx)
        .await?;
        let _ = UnitKind::ALL;
        Ok(true)
    }

    pub(crate) async fn add_exhaustion(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
        points: i32,
        at: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        let Some(kingdom) = Self::kingdom_of(tx, player).await? else {
            return Ok(());
        };
        let decay = self.economy().territory.exhaustion_decay_per_hour;
        sqlx::query(
            "UPDATE kingdoms SET war_exhaustion = LEAST(300, GREATEST(0, war_exhaustion - $3 * \
               FLOOR(EXTRACT(EPOCH FROM ($4 - COALESCE(exhaustion_at, $4))) / 3600)::int) + $2), \
             exhaustion_at = $4 WHERE id = $1",
        )
        .bind(kingdom)
        .bind(points)
        .bind(decay)
        .bind(at)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    pub(crate) async fn exhaustion_of(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
        at: DateTime<Utc>,
    ) -> Result<i32, sqlx::Error> {
        let Some(kingdom) = Self::kingdom_of(tx, player).await? else {
            return Ok(0);
        };
        let row: Option<(i32, Option<DateTime<Utc>>)> =
            sqlx::query_as("SELECT war_exhaustion, exhaustion_at FROM kingdoms WHERE id = $1")
                .bind(kingdom)
                .fetch_optional(&mut **tx)
                .await?;
        Ok(row.map_or(0, |(value, since)| {
            let hours = since.map_or(0, |since| (at - since).num_hours());
            rules::decayed_exhaustion(&self.economy().territory, value, hours)
        }))
    }

    /// Give up a frontier tile (never a homeland or settlement tile).
    pub async fn abandon_tile(
        &self,
        player: PlayerId,
        coord: AxialCoord,
    ) -> Result<(), ConquestError> {
        let now = self.now();
        let mut tx = self.pool().begin().await?;
        let tile: Option<(i64, String, Option<Uuid>)> = sqlx::query_as(
            "SELECT id, tile_class, owner_player_id FROM world_tiles \
             WHERE world_id = $1 AND q = $2 AND r = $3 FOR UPDATE",
        )
        .bind(self.record().id)
        .bind(coord.q)
        .bind(coord.r)
        .fetch_optional(&mut *tx)
        .await?;
        let (tile_id, class, owner) = tile.ok_or(ConquestError::OutOfBounds)?;
        if owner != Some(player.as_uuid()) {
            return Err(ConquestError::TileNotOwned);
        }
        if class == "homeland" {
            return Err(ConquestError::HomelandTile);
        }
        let (busy,): (bool,) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM buildings WHERE tile_id = $1) \
             OR EXISTS (SELECT 1 FROM construction_queue WHERE tile_id = $1 AND status = 'pending')",
        )
        .bind(tile_id)
        .fetch_one(&mut *tx)
        .await?;
        if busy {
            return Err(ConquestError::TileInUse);
        }
        sqlx::query(
            "UPDATE territory_ownership SET released_at = $2 WHERE tile_id = $1 AND released_at IS NULL",
        )
        .bind(tile_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE world_tiles SET owner_player_id = NULL, kingdom_id = NULL, protected_until = NULL \
             WHERE id = $1",
        )
        .bind(tile_id)
        .execute(&mut *tx)
        .await?;

        let center = province::province_of(coord);
        let province_id = self.ensure_province(&mut tx, center).await?;
        let (remaining,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM world_tiles WHERE world_id = $1 AND owner_player_id = $4 \
               AND q BETWEEN $2 - 3 AND $2 + 3 AND r BETWEEN $3 - 3 AND $3 + 3 \
               AND ABS((q - $2) + (r - $3)) <= 3",
        )
        .bind(self.record().id)
        .bind(center.q)
        .bind(center.r)
        .bind(player.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
        if remaining == 0 {
            sqlx::query(
                "UPDATE province_state SET controller_player_id = NULL, kingdom_id = NULL \
                 WHERE province_id = $1 AND controller_player_id = $2",
            )
            .bind(province_id)
            .bind(player.as_uuid())
            .execute(&mut *tx)
            .await?;
            self.advance_province(&mut tx, province_id, ProvinceStatus::Abandoned)
                .await?;
        }
        self.chronicle(
            &mut tx,
            Entry {
                kind: "territory_abandoned",
                key: format!(
                    "abandon:{}:{}:{}:{}",
                    player,
                    coord.q,
                    coord.r,
                    now.timestamp_micros()
                ),
                province: Some(province_id),
                tile: Some(coord),
                actor: Some(player.as_uuid()),
                from: Some(player.as_uuid()),
                ..Entry::default()
            },
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn province_view(&self, center: AxialCoord) -> Result<ProvinceView, ConquestError> {
        self.complete_due_sieges().await.ok();
        let center = self.valid_province(center)?;
        let row: Option<(i64,)> = sqlx::query_as(
            "SELECT id FROM provinces WHERE world_id = $1 AND center_q = $2 AND center_r = $3",
        )
        .bind(self.record().id)
        .bind(center.q)
        .bind(center.r)
        .fetch_optional(self.pool())
        .await?;
        let Some((id,)) = row else {
            return Ok(ProvinceView {
                center,
                status: ProvinceStatus::Unclaimed,
                controller: None,
                kingdom: None,
                governor: None,
                previous_controller: None,
                restitution_player: None,
                restitution_until: None,
                strategic_value: 1,
                owners: Vec::new(),
                siege: None,
            });
        };
        let state = sqlx::query_as::<_, StateRow>(
            "SELECT status, controller_player_id, kingdom_id, governor_player_id, \
             previous_controller_player_id, restitution_player_id, restitution_until, \
             strategic_value FROM province_state WHERE province_id = $1",
        )
        .bind(id)
        .fetch_one(self.pool())
        .await?;
        let owners: Vec<(Uuid, i64)> = sqlx::query_as(
            "SELECT owner_player_id, count(*) FROM world_tiles \
             WHERE world_id = $1 AND owner_player_id IS NOT NULL \
               AND q BETWEEN $2 - 3 AND $2 + 3 AND r BETWEEN $3 - 3 AND $3 + 3 \
               AND ABS((q - $2) + (r - $3)) <= 3 \
             GROUP BY owner_player_id ORDER BY count(*) DESC, owner_player_id",
        )
        .bind(self.record().id)
        .bind(center.q)
        .bind(center.r)
        .fetch_all(self.pool())
        .await?;
        let siege = sqlx::query_as::<_, SiegeRow>(siege_select!(
            "WHERE s.province_id = $1 AND s.status IN ('siege', 'occupied') \
             ORDER BY s.started_at DESC LIMIT 1"
        ))
        .bind(id)
        .fetch_optional(self.pool())
        .await?;
        Ok(ProvinceView {
            center,
            status: ProvinceStatus::parse(&state.status).unwrap_or(ProvinceStatus::Unclaimed),
            controller: state.controller_player_id,
            kingdom: state.kingdom_id,
            governor: state.governor_player_id,
            previous_controller: state.previous_controller_player_id,
            restitution_player: state.restitution_player_id,
            restitution_until: state.restitution_until,
            strategic_value: state.strategic_value,
            owners,
            siege,
        })
    }

    /// Provinces already known to the world near a coordinate (for map
    /// streaming: only materialized provinces are returned).
    pub async fn provinces_near(
        &self,
        around: AxialCoord,
        radius: i32,
    ) -> Result<Vec<ProvinceView>, ConquestError> {
        let reach = radius.clamp(1, 4) * 8;
        let centers: Vec<(i32, i32)> = sqlx::query_as(
            "SELECT center_q, center_r FROM provinces WHERE world_id = $1 \
               AND center_q BETWEEN $2 - $4 AND $2 + $4 AND center_r BETWEEN $3 - $4 AND $3 + $4 \
             ORDER BY center_q, center_r LIMIT 64",
        )
        .bind(self.record().id)
        .bind(around.q)
        .bind(around.r)
        .bind(reach)
        .fetch_all(self.pool())
        .await?;
        let mut out = Vec::new();
        for (q, r) in centers {
            out.push(self.province_view(AxialCoord::new(q, r)).await?);
        }
        Ok(out)
    }

    pub async fn homeland(&self, player: PlayerId) -> Result<HomelandView, ConquestError> {
        self.complete_due_sieges().await.ok();
        let tiles: Vec<(i32, i32)> = sqlx::query_as(
            "SELECT q, r FROM world_tiles WHERE world_id = $1 AND owner_player_id = $2 \
               AND tile_class = 'homeland' ORDER BY q, r",
        )
        .bind(self.record().id)
        .bind(player.as_uuid())
        .fetch_all(self.pool())
        .await?;
        let (shield,): (Option<DateTime<Utc>>,) =
            sqlx::query_as("SELECT homeland_shield_until FROM players WHERE id = $1")
                .bind(player.as_uuid())
                .fetch_one(self.pool())
                .await?;
        let occupation = sqlx::query_as::<_, SiegeRow>(siege_select!(
            "WHERE s.defender_player_id = $1 AND s.target_kind = 'homeland' \
             AND s.status IN ('siege', 'occupied') ORDER BY s.started_at DESC LIMIT 1"
        ))
        .bind(player.as_uuid())
        .fetch_optional(self.pool())
        .await?;
        Ok(HomelandView {
            tiles: tiles
                .into_iter()
                .map(|(q, r)| AxialCoord::new(q, r))
                .collect(),
            shield_until: shield.filter(|until| *until > self.now()),
            occupation,
        })
    }

    pub async fn sieges_of(&self, player: PlayerId) -> Result<Vec<SiegeRow>, ConquestError> {
        self.complete_due_sieges().await.ok();
        Ok(sqlx::query_as::<_, SiegeRow>(siege_select!(
            "WHERE s.attacker_player_id = $1 OR s.defender_player_id = $1 \
             ORDER BY s.started_at DESC LIMIT 50"
        ))
        .bind(player.as_uuid())
        .fetch_all(self.pool())
        .await?)
    }

    /// Verify the ownership invariants and repair what can be repaired.
    pub async fn reconcile(&self) -> Result<ReconcileReport, ConquestError> {
        let mut report = ReconcileReport {
            sieges_completed: self.complete_due_sieges().await?,
            ..ReconcileReport::default()
        };
        let world = self.record().id;
        let mut tx = self.pool().begin().await?;

        // Owned tiles must have exactly one open ledger row for the right owner.
        let missing: Vec<(i64, i32, i32, Uuid)> = sqlx::query_as(
            "SELECT t.id, t.q, t.r, t.owner_player_id FROM world_tiles t \
             WHERE t.world_id = $1 AND t.owner_player_id IS NOT NULL AND NOT EXISTS ( \
               SELECT 1 FROM territory_ownership o WHERE o.tile_id = t.id \
                 AND o.released_at IS NULL AND o.player_id = t.owner_player_id) \
             FOR UPDATE OF t",
        )
        .bind(world)
        .fetch_all(&mut *tx)
        .await?;
        for (tile_id, q, r, owner) in missing {
            sqlx::query(
                "UPDATE territory_ownership SET released_at = now() \
                 WHERE tile_id = $1 AND released_at IS NULL",
            )
            .bind(tile_id)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO territory_ownership (world_id, tile_id, player_id, claim_reason) \
                 VALUES ($1, $2, $3, 'reconciled')",
            )
            .bind(world)
            .bind(tile_id)
            .bind(owner)
            .execute(&mut *tx)
            .await?;
            report
                .repairs
                .push(format!("ledger row restored for ({q}, {r})"));
            self.chronicle(
                &mut tx,
                Entry {
                    kind: "reconciled",
                    key: format!(
                        "reconcile:ledger:{tile_id}:{}",
                        self.now().timestamp_micros()
                    ),
                    tile: Some(AxialCoord::new(q, r)),
                    to: Some(owner),
                    ..Entry::default()
                },
            )
            .await?;
        }

        // Unowned tiles must not have an open ledger row.
        let stale = sqlx::query(
            "UPDATE territory_ownership o SET released_at = now() FROM world_tiles t \
             WHERE o.tile_id = t.id AND t.world_id = $1 AND t.owner_player_id IS NULL \
               AND o.released_at IS NULL",
        )
        .bind(world)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if stale > 0 {
            report
                .repairs
                .push(format!("{stale} stale ledger rows released"));
        }

        // A controller must still hold land in the province.
        let orphaned = sqlx::query(
            "UPDATE province_state ps SET controller_player_id = NULL, kingdom_id = NULL \
             FROM provinces p WHERE ps.province_id = p.id AND p.world_id = $1 \
               AND ps.controller_player_id IS NOT NULL AND NOT EXISTS ( \
                 SELECT 1 FROM world_tiles t WHERE t.world_id = p.world_id \
                   AND t.owner_player_id = ps.controller_player_id \
                   AND t.q BETWEEN p.center_q - 3 AND p.center_q + 3 \
                   AND t.r BETWEEN p.center_r - 3 AND p.center_r + 3 \
                   AND ABS((t.q - p.center_q) + (t.r - p.center_r)) <= 3)",
        )
        .bind(world)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if orphaned > 0 {
            report
                .repairs
                .push(format!("{orphaned} province controllers cleared"));
        }
        tx.commit().await?;
        Ok(report)
    }
}
