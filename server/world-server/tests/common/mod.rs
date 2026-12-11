//! Shared live-PostgreSQL harness. Time is driven by a `ManualClock`.
#![allow(dead_code)]

use std::sync::Arc;

use chrono::{DateTime, TimeDelta, Utc};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tol_config::{EconomyConfig, MilitaryConfig, TerritoryConfig, WorldConfig};
use tol_core::{hex, pathfinding};
use tol_model::{AxialCoord, PlayerId, ResourceKind, Troops};
use tol_world::{Clock, ManualClock, WorldService, ensure_world};
use uuid::Uuid;

pub struct Player {
    pub id: PlayerId,
    pub center: AxialCoord,
    pub granted: Vec<AxialCoord>,
}

pub struct Harness {
    pub pool: PgPool,
    pub service: WorldService,
    pub clock: Arc<ManualClock>,
    pub military: MilitaryConfig,
}

pub async fn harness_with(territory: TerritoryConfig) -> Option<Harness> {
    let url = std::env::var("DATABASE_URL").ok()?;
    let pool = PgPoolOptions::new()
        .max_connections(16)
        .connect(&url)
        .await
        .expect("connect");
    sqlx::migrate!("../../database/migrations")
        .run(&pool)
        .await
        .expect("migrate");

    let military = MilitaryConfig {
        max_move_distance: 40,
        sight_settlement: 5, // the tests place players close together and expect fog
        ..MilitaryConfig::default()
    };
    let economy = EconomyConfig {
        military: military.clone(),
        territory,
        ..EconomyConfig::default()
    };
    let world = ensure_world(
        &pool,
        &format!("war-{}", Uuid::new_v4()),
        &WorldConfig::default(),
    )
    .await
    .expect("world");
    // Noon UTC, at least 25h ahead of real time: game-day rules (daily caps) are bucketed by calendar
    // day, so a test that spans an hour must never straddle midnight whatever time it is run.
    let clock = Arc::new(ManualClock::new(safe_test_start()));
    let service = WorldService::new(pool.clone(), world, economy)
        .with_clock(clock.clone())
        .with_manual_live();
    Some(Harness {
        pool,
        service,
        clock,
        military,
    })
}

/// Troops are trained in buildings, so tests that recruit first get one of each training building (finished,
/// inserted directly on free land the player owns, so no build time is spent).
pub trait RecruitTrained {
    async fn recruit_trained(
        &self,
        player: PlayerId,
        name: Option<String>,
        troops: Troops,
    ) -> Result<tol_world::RecruitOutcome, tol_world::MilitaryError>;

    /// One finished barracks, archery range and stable on free land the player owns.
    async fn add_training_buildings(&self, player: PlayerId);
}

impl RecruitTrained for WorldService {
    async fn recruit_trained(
        &self,
        player: PlayerId,
        name: Option<String>,
        troops: Troops,
    ) -> Result<tol_world::RecruitOutcome, tol_world::MilitaryError> {
        self.add_training_buildings(player).await;
        self.recruit(player, name, troops).await
    }

    async fn add_training_buildings(&self, player: PlayerId) {
        for kind in [
            tol_model::BuildingKind::Barracks,
            tol_model::BuildingKind::ArcheryRange,
            tol_model::BuildingKind::Stable,
        ] {
            sqlx::query(
                "INSERT INTO buildings (id, world_id, player_id, settlement_id, tile_id, kind) \
                 SELECT $1, $2, $3, s.id, \
                        (SELECT t.id FROM world_tiles t \
                         WHERE t.world_id = $2 AND t.owner_player_id = $3 AND t.id <> s.tile_id \
                           AND NOT EXISTS (SELECT 1 FROM buildings b WHERE b.tile_id = t.id) \
                           AND NOT EXISTS (SELECT 1 FROM construction_queue c \
                                           WHERE c.tile_id = t.id AND c.status = 'pending') \
                         ORDER BY t.q DESC, t.r DESC LIMIT 1), $4 \
                 FROM settlements s \
                 WHERE s.player_id = $3 \
                   AND NOT EXISTS (SELECT 1 FROM buildings b WHERE b.player_id = $3 AND b.kind = $4)",
            )
            .bind(Uuid::now_v7())
            .bind(self.record().id)
            .bind(player.as_uuid())
            .bind(kind.code())
            .execute(self.pool())
            .await
            .unwrap();
        }
    }
}

impl Harness {
    pub async fn add_player(&self, protected_until: DateTime<Utc>) -> Player {
        let user = Uuid::now_v7();
        let id = PlayerId::new();
        sqlx::query(
            "INSERT INTO users (id, username, username_lower, password_hash) \
             VALUES ($1, $2, $2, 'x')",
        )
        .bind(user)
        .bind(format!("u{}", user.simple()))
        .execute(&self.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO players (id, user_id, world_id, display_name, civilization) \
             VALUES ($1, $2, $3, 'Tester', 'Test')",
        )
        .bind(id.as_uuid())
        .bind(user)
        .bind(self.service.record().id)
        .execute(&self.pool)
        .await
        .unwrap();
        let outcome = self
            .service
            .found_settlement(id, "Camp".to_string(), None, protected_until)
            .await
            .expect("found settlement");
        Player {
            id,
            center: outcome.settlement.coord,
            granted: outcome
                .granted_tiles
                .iter()
                .map(|tile| AxialCoord::new(tile.q, tile.r))
                .collect(),
        }
    }

    pub async fn open_player(&self) -> Player {
        self.add_player(self.clock.now() - TimeDelta::hours(1))
            .await
    }

    pub async fn set_amounts(&self, player: PlayerId, food: i64, wood: i64, stone: i64, gold: i64) {
        self.service.economy_snapshot(player).await.unwrap();
        for (kind, amount) in [
            (ResourceKind::Food, food),
            (ResourceKind::Wood, wood),
            (ResourceKind::Stone, stone),
            (ResourceKind::Gold, gold),
        ] {
            sqlx::query(
                "UPDATE player_resources SET amount = $3 WHERE player_id = $1 AND resource = $2",
            )
            .bind(player.as_uuid())
            .bind(kind.code())
            .bind(amount)
            .execute(&self.pool)
            .await
            .unwrap();
        }
    }

    pub async fn amount(&self, player: PlayerId, kind: ResourceKind) -> i64 {
        let snapshot = self.service.economy_snapshot(player).await.unwrap();
        snapshot.stocks[kind.index()].amount
    }

    /// A tile of `target` that `from` can reach, never the settlement itself.
    pub fn reachable_tile(&self, from: AxialCoord, target: &Player) -> AxialCoord {
        target
            .granted
            .iter()
            .copied()
            .filter(|tile| *tile != target.center)
            .find(|tile| {
                pathfinding::find_path(
                    &WorldConfig::default(),
                    from,
                    *tile,
                    self.military.max_move_distance,
                    self.military.seconds_per_tile,
                    200,
                )
                .is_some()
            })
            .expect("a reachable enemy tile")
    }

    /// Claim an unowned land tile next to the player's homeland that `near`
    /// can reach, giving them a frontier tile to defend.
    pub async fn claim_frontier(&self, player: &Player, near: AxialCoord) -> AxialCoord {
        self.set_amounts(player.id, 1_000, 1_000, 1_000, 1_000)
            .await;
        for tile in &player.granted {
            for next in hex::neighbors(*tile) {
                let free = tol_core::worldgen::generate_tile(&WorldConfig::default(), next)
                    .is_some_and(|generated| generated.terrain.is_claimable())
                    && self.owner(next).await.is_none();
                // a province of its own: none of its tiles touch the attacker's homeland
                if free
                    && tol_core::province::province_tiles(tol_core::province::province_of(next))
                        .iter()
                        .all(|t| hex::distance(*t, near) > 1)
                    && self.can_reach(near, next)
                    && self.service.claim_tile(player.id, next).await.is_ok()
                {
                    return next;
                }
            }
        }
        panic!("no claimable frontier tile near the homeland");
    }

    pub async fn war(&self, a: &Player, b: &Player) {
        self.service
            .declare_war(a.id, b.id)
            .await
            .expect("declare war");
    }

    pub fn can_reach(&self, from: AxialCoord, to: AxialCoord) -> bool {
        pathfinding::find_path(
            &WorldConfig::default(),
            from,
            to,
            self.military.max_move_distance,
            self.military.seconds_per_tile,
            200,
        )
        .is_some()
    }

    pub fn warp_to(&self, instant: DateTime<Utc>) {
        let delta = instant - self.clock.now() + TimeDelta::seconds(1);
        if delta > TimeDelta::zero() {
            self.clock.advance(delta);
        }
    }

    pub async fn arm_and_march(
        &self,
        player: &Player,
        troops: Troops,
        target: AxialCoord,
    ) -> tol_model::Army {
        self.set_amounts(player.id, 1_000, 1_000, 1_000, 1_000)
            .await;
        let recruited = self
            .service
            .recruit_trained(player.id, None, troops)
            .await
            .unwrap();
        self.clock.advance(TimeDelta::seconds(11));
        self.service
            .move_army(player.id, recruited.army.id, target)
            .await
            .unwrap()
    }

    pub async fn count(&self, sql: &'static str, bind: Uuid) -> i64 {
        let (count,): (i64,) = sqlx::query_as(sql)
            .bind(bind)
            .fetch_one(&self.pool)
            .await
            .unwrap();
        count
    }

    pub async fn owner(&self, tile: AxialCoord) -> Option<Uuid> {
        let (owner,): (Option<Uuid>,) = sqlx::query_as(
            "SELECT owner_player_id FROM world_tiles WHERE world_id = $1 AND q = $2 AND r = $3",
        )
        .bind(self.service.record().id)
        .bind(tile.q)
        .bind(tile.r)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        owner
    }
}

pub async fn harness() -> Option<Harness> {
    harness_with(TerritoryConfig::default()).await
}

pub struct Occupation {
    pub center: AxialCoord,
    pub tiles: Vec<AxialCoord>,
    pub siege: tol_world::SiegeRow,
}

impl Harness {
    /// Give `player` `count` frontier tiles in one province and return them.
    pub async fn claim_in_one_province(
        &self,
        player: &Player,
        near: AxialCoord,
        count: usize,
    ) -> Vec<AxialCoord> {
        let first = self.claim_frontier(player, near).await;
        let center = tol_core::province::province_of(first);
        let mut tiles = vec![first];
        self.set_amounts(player.id, 1_000, 1_000, 1_000, 1_000)
            .await;
        for candidate in tol_core::province::province_tiles(center) {
            if tiles.len() == count {
                break;
            }
            let free = tol_core::worldgen::generate_tile(&WorldConfig::default(), candidate)
                .is_some_and(|generated| generated.terrain.is_claimable())
                && self.owner(candidate).await.is_none();
            if free
                && self.can_reach(near, candidate)
                && self.service.claim_tile(player.id, candidate).await.is_ok()
            {
                tiles.push(candidate);
            }
        }
        assert_eq!(
            tiles.len(),
            count,
            "could not claim enough tiles in one province"
        );
        tiles
    }

    /// Drive a province siege to the point of occupation: battles on the
    /// defender's frontier tiles, then the siege, then the winning pressure.
    pub async fn occupy_province(
        &self,
        attacker: &Player,
        defender: &Player,
        troops: Troops,
    ) -> Occupation {
        let tiles = self
            .claim_in_one_province(defender, attacker.center, 2)
            .await;
        self.occupy_tiles(attacker, defender, troops, tiles).await
    }

    /// Like [`Self::occupy_province`] for frontier tiles the defender already holds.
    pub async fn occupy_tiles(
        &self,
        attacker: &Player,
        defender: &Player,
        troops: Troops,
        tiles: Vec<AxialCoord>,
    ) -> Occupation {
        let center = tol_core::province::province_of(tiles[0]);
        self.war(attacker, defender).await;
        let first = self.arm_and_march(attacker, troops, tiles[0]).await;
        self.warp_to(first.arrives_at.unwrap());
        self.service.resolve_due_arrivals().await.unwrap();

        let siege = self
            .service
            .start_siege(attacker.id, center, tol_model::SiegeKind::Province, None)
            .await
            .expect("start siege");
        let army = self
            .service
            .list_armies(attacker.id)
            .await
            .unwrap()
            .remove(0);
        let mut at = tiles[0];
        for next in [tiles[1], tiles[0]] {
            self.clock.advance(TimeDelta::minutes(11));
            let moved = self
                .service
                .move_army(attacker.id, army.id, next)
                .await
                .expect("march between defended tiles");
            self.warp_to(moved.arrives_at.unwrap());
            self.service.resolve_due_arrivals().await.unwrap();
            at = next;
        }
        let _ = at;
        let siege = self
            .service
            .sieges_of(attacker.id)
            .await
            .unwrap()
            .into_iter()
            .find(|row| row.id == siege.id)
            .unwrap();
        Occupation {
            center,
            tiles,
            siege,
        }
    }
}

/// Noon UTC on the first day that is at least 25 hours from now.
pub fn safe_test_start() -> DateTime<Utc> {
    let earliest = Utc::now() + TimeDelta::hours(25);
    let noon = earliest
        .date_naive()
        .and_hms_opt(12, 0, 0)
        .expect("valid time")
        .and_utc();
    if noon >= earliest {
        noon
    } else {
        noon + TimeDelta::days(1)
    }
}
