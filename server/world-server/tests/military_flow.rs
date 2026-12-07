//! Live PostgreSQL verification of armies, movement, and combat.
//! Skipped unless `DATABASE_URL` is set. Time is driven by a `ManualClock`.

#[path = "common/mod.rs"]
mod common;
use common::RecruitTrained;

use std::sync::Arc;

use chrono::{DateTime, TimeDelta, Utc};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tol_config::{EconomyConfig, MilitaryConfig, WorldConfig};
use tol_core::{combat, economy::EconomyRejection, hex, pathfinding, realtime};
use tol_model::{ArmyId, ArmyStatus, AxialCoord, PlayerId, ResourceKind, Troops};
use tol_world::{Clock, EconomyError, ManualClock, MilitaryError, WorldService, ensure_world};
use uuid::Uuid;

struct Player {
    id: PlayerId,
    center: AxialCoord,
    granted: Vec<AxialCoord>,
}

struct Harness {
    pool: PgPool,
    service: WorldService,
    clock: Arc<ManualClock>,
    military: MilitaryConfig,
}

async fn harness() -> Option<Harness> {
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
        ..MilitaryConfig::default()
    };
    let economy = EconomyConfig {
        military: military.clone(),
        ..EconomyConfig::default()
    };
    let world = ensure_world(
        &pool,
        &format!("war-{}", Uuid::new_v4()),
        &WorldConfig::default(),
    )
    .await
    .expect("world");
    let clock = Arc::new(ManualClock::new(Utc::now() + TimeDelta::hours(25)));
    let service = WorldService::new(pool.clone(), world, economy).with_clock(clock.clone());
    Some(Harness {
        pool,
        service,
        clock,
        military,
    })
}

impl Harness {
    async fn add_player(&self, protected_until: DateTime<Utc>) -> Player {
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

    async fn open_player(&self) -> Player {
        self.add_player(self.clock.now() - TimeDelta::hours(1))
            .await
    }

    async fn set_amounts(&self, player: PlayerId, food: i64, wood: i64, stone: i64, gold: i64) {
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

    async fn amount(&self, player: PlayerId, kind: ResourceKind) -> i64 {
        let snapshot = self.service.economy_snapshot(player).await.unwrap();
        snapshot.stocks[kind.index()].amount
    }

    /// A tile of `target` that `from` can reach, never the settlement itself.
    fn reachable_tile(&self, from: AxialCoord, target: &Player) -> AxialCoord {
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
    async fn claim_frontier(&self, player: &Player, near: AxialCoord) -> AxialCoord {
        self.set_amounts(player.id, 1_000, 1_000, 1_000, 1_000)
            .await;
        for tile in &player.granted {
            for next in hex::neighbors(*tile) {
                let free = tol_core::worldgen::generate_tile(&WorldConfig::default(), next)
                    .is_some_and(|generated| generated.terrain.is_claimable())
                    && self.owner(next).await.is_none();
                if free
                    && self.can_reach(near, next)
                    && self.service.claim_tile(player.id, next).await.is_ok()
                {
                    return next;
                }
            }
        }
        panic!("no claimable frontier tile near the homeland");
    }

    async fn war(&self, a: &Player, b: &Player) {
        self.service
            .declare_war(a.id, b.id)
            .await
            .expect("declare war");
    }

    fn can_reach(&self, from: AxialCoord, to: AxialCoord) -> bool {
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

    fn warp_to(&self, instant: DateTime<Utc>) {
        let delta = instant - self.clock.now() + TimeDelta::seconds(1);
        if delta > TimeDelta::zero() {
            self.clock.advance(delta);
        }
    }

    async fn arm_and_march(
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

    async fn count(&self, sql: &'static str, bind: Uuid) -> i64 {
        let (count,): (i64,) = sqlx::query_as(sql)
            .bind(bind)
            .fetch_one(&self.pool)
            .await
            .unwrap();
        count
    }

    async fn owner(&self, tile: AxialCoord) -> Option<Uuid> {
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

#[tokio::test]
async fn troops_are_trained_only_in_their_buildings() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    h.set_amounts(a.id, 1_000, 1_000, 1_000, 1_000).await;
    // the Town Hall trains builders, never troops
    for troops in [
        Troops::new(1, 0, 0),
        Troops::new(0, 1, 0),
        Troops::new(0, 0, 1),
    ] {
        assert!(matches!(
            h.service.recruit(a.id, None, troops).await,
            Err(MilitaryError::NeedsTrainingBuilding)
        ));
    }
    // a barracks (finished) trains spearmen and nothing else
    h.service
        .recruit_trained(a.id, None, Troops::new(1, 0, 0))
        .await
        .unwrap();
    sqlx::query("DELETE FROM buildings WHERE player_id = $1 AND kind <> $2")
        .bind(a.id.as_uuid())
        .bind(tol_model::BuildingKind::Barracks.code())
        .execute(&h.pool)
        .await
        .unwrap();
    assert!(
        h.service
            .recruit(a.id, None, Troops::new(1, 0, 0))
            .await
            .is_ok()
    );
    assert!(matches!(
        h.service.recruit(a.id, None, Troops::new(0, 1, 0)).await,
        Err(MilitaryError::NeedsTrainingBuilding)
    ));
    // a damaged barracks cannot train
    sqlx::query("UPDATE buildings SET condition = 'damaged' WHERE player_id = $1")
        .bind(a.id.as_uuid())
        .execute(&h.pool)
        .await
        .unwrap();
    assert!(matches!(
        h.service.recruit(a.id, None, Troops::new(1, 0, 0)).await,
        Err(MilitaryError::NeedsTrainingBuilding)
    ));
}

#[tokio::test]
async fn recruitment_costs_supply_and_upkeep() {
    let Some(h) = harness().await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let a = h.open_player().await;
    h.set_amounts(a.id, 500, 500, 500, 500).await;

    let recruited = h
        .service
        .recruit_trained(a.id, Some("Vanguard".into()), Troops::new(5, 0, 0))
        .await
        .unwrap();
    assert_eq!(recruited.army.name, "Vanguard");
    assert_eq!(recruited.army.coord, a.center);
    assert_eq!(h.amount(a.id, ResourceKind::Gold).await, 500 - 75);
    assert_eq!(
        recruited.snapshot.stocks[ResourceKind::Food.index()].production_per_hour,
        -5,
        "five spearmen eat five food per hour"
    );

    assert!(matches!(
        h.service
            .reinforce(a.id, recruited.army.id, Troops::new(0, 2, 0))
            .await,
        Err(MilitaryError::ArmyNotReady)
    ));

    let food = h.amount(a.id, ResourceKind::Food).await;
    h.clock.advance(TimeDelta::hours(1));
    assert_eq!(h.amount(a.id, ResourceKind::Food).await, food - 5);

    for bad in [
        Troops::default(),
        Troops::new(-1, 3, 0),
        Troops::new(101, 0, 0),
    ] {
        assert!(matches!(
            h.service.recruit_trained(a.id, None, bad).await,
            Err(MilitaryError::InvalidTroops)
        ));
    }
    assert!(matches!(
        h.service
            .recruit_trained(a.id, None, Troops::new(16, 0, 0))
            .await,
        Err(MilitaryError::SupplyExceeded)
    ));

    h.set_amounts(a.id, 500, 500, 500, 0).await;
    assert!(matches!(
        h.service
            .recruit_trained(a.id, None, Troops::new(1, 0, 0))
            .await,
        Err(MilitaryError::Economy(EconomyError::Rejected(
            EconomyRejection::InsufficientResources
        )))
    ));

    h.set_amounts(a.id, 500, 500, 500, 500).await;
    let reinforced = h
        .service
        .reinforce(a.id, recruited.army.id, Troops::new(0, 2, 0))
        .await
        .unwrap();
    assert_eq!(reinforced.army.troops, Troops::new(5, 2, 0));

    let after = h.service.disband(a.id, recruited.army.id).await.unwrap();
    assert_eq!(
        after.stocks[ResourceKind::Food.index()].production_per_hour,
        0
    );
    assert!(h.service.list_armies(a.id).await.unwrap().is_empty());
}

#[tokio::test]
async fn orders_are_validated_server_side() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.add_player(h.clock.now() + TimeDelta::hours(72)).await;
    h.set_amounts(a.id, 1_000, 1_000, 1_000, 1_000).await;
    let army = h
        .service
        .recruit_trained(a.id, None, Troops::new(3, 0, 0))
        .await
        .unwrap()
        .army;
    let enemy_tile = h.reachable_tile(a.center, &b);

    assert!(matches!(
        h.service.move_army(a.id, army.id, enemy_tile).await,
        Err(MilitaryError::ArmyNotReady)
    ));
    h.clock.advance(TimeDelta::seconds(11));

    assert!(matches!(
        h.service.move_army(b.id, army.id, enemy_tile).await,
        Err(MilitaryError::ArmyNotFound)
    ));
    assert!(matches!(
        h.service.move_army(a.id, ArmyId::new(), enemy_tile).await,
        Err(MilitaryError::ArmyNotFound)
    ));
    assert!(matches!(
        h.service.move_army(a.id, army.id, a.center).await,
        Err(MilitaryError::SameTile)
    ));
    assert!(matches!(
        h.service
            .move_army(a.id, army.id, AxialCoord::new(-9_999, 9_999))
            .await,
        Err(MilitaryError::InvalidDestination)
    ));
    assert!(matches!(
        h.service.move_army(a.id, army.id, c.granted[1]).await,
        Err(MilitaryError::Protected)
    ));

    let water = hex::spiral(a.center, 30).into_iter().find(|coord| {
        tol_core::worldgen::generate_tile(&WorldConfig::default(), *coord)
            .is_some_and(|tile| combat::movement_cost_percent(tile.terrain).is_none())
    });
    if let Some(water) = water {
        assert!(matches!(
            h.service.move_army(a.id, army.id, water).await,
            Err(MilitaryError::Impassable)
        ));
    }
    let far = AxialCoord::new(a.center.q + 60, a.center.r);
    assert!(matches!(
        h.service.move_army(a.id, army.id, far).await,
        Err(MilitaryError::Unreachable | MilitaryError::InvalidDestination)
    ));

    assert!(matches!(
        h.service.move_army(a.id, army.id, enemy_tile).await,
        Err(MilitaryError::NoWar)
    ));
    h.war(&a, &b).await;
    let moving = h
        .service
        .move_army(a.id, army.id, enemy_tile)
        .await
        .unwrap();
    assert_eq!(moving.status, ArmyStatus::Moving);
    assert!(moving.arrives_at.unwrap() > h.clock.now());
    assert!(matches!(
        h.service.move_army(a.id, army.id, enemy_tile).await,
        Err(MilitaryError::ArmyNotIdle)
    ));
    assert!(matches!(
        h.service.disband(a.id, army.id).await,
        Err(MilitaryError::ArmyNotIdle)
    ));
}

#[tokio::test]
async fn a_won_battle_plunders_and_is_replayable_but_does_not_take_land_alone() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let target = h.claim_frontier(&b, a.center).await;
    h.war(&a, &b).await;

    let b_before = [
        h.amount(b.id, ResourceKind::Food).await,
        h.amount(b.id, ResourceKind::Wood).await,
        h.amount(b.id, ResourceKind::Stone).await,
        h.amount(b.id, ResourceKind::Gold).await,
    ];
    let moving = h.arm_and_march(&a, Troops::new(0, 0, 10), target).await;
    h.warp_to(moving.arrives_at.unwrap());
    let armies = h.service.list_armies(a.id).await.unwrap();
    assert_eq!(armies.len(), 1);
    assert_eq!(armies[0].status, ArmyStatus::Idle);
    assert_eq!(armies[0].coord, target);
    assert_eq!(
        h.owner(target).await,
        Some(b.id.as_uuid()),
        "territory changes hands only through the siege lifecycle"
    );

    let report = h.service.battles(a.id, 10).await.unwrap().remove(0);
    assert!(report.attacker_wins);
    assert!(!report.tile_captured && !report.settlement_fell);
    assert_eq!(h.service.battles(b.id, 10).await.unwrap().len(), 1);
    assert_eq!(
        h.service.battle(b.id, report.id).await.unwrap().id,
        report.id
    );

    let take = |value: i64| value * h.military.plunder_percent / 100;
    assert_eq!(report.plunder[0], take(b_before[0]));
    assert_eq!(report.plunder[3], take(b_before[3]));
    assert_eq!(
        h.amount(b.id, ResourceKind::Gold).await,
        b_before[3] - report.plunder[3]
    );

    assert_eq!(report.mode, "sim");
    assert!(report.ticks >= 0, "an undefended tile falls at tick zero");
    let input = realtime::SimInput {
        seed: report.seed.cast_unsigned(),
        attacker: report.attacker_troops,
        defender: report.defender_troops,
        militia: report.militia,
        terrain_defense_percent: report.terrain_defense_percent,
        fortification_percent: report.fortification_percent,
        variance_percent: report.variance_percent,
    };
    let mut replay = realtime::Battle::new(&h.military, input);
    replay.run(&[]);
    let replayed = replay.outcome().unwrap();
    assert_eq!(
        replayed.ticks, report.ticks,
        "the stored inputs replay the same fight"
    );
    assert_eq!(
        report.attacker_troops.minus(&report.attacker_losses),
        replayed.attacker_survivors
    );
    assert_eq!(
        replayed.winner == realtime::Side::Attacker,
        report.attacker_wins
    );

    assert_eq!(
        h.service.resolve_due_arrivals().await.unwrap(),
        0,
        "never resolves twice"
    );
}

#[tokio::test]
async fn defended_settlement_repels_a_weak_attack() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    h.set_amounts(b.id, 1_000, 1_000, 1_000, 1_000).await;
    let guard = h
        .service
        .recruit_trained(b.id, Some("Guard".into()), Troops::new(8, 0, 0))
        .await
        .unwrap()
        .army;

    h.war(&a, &b).await;
    let moving = h.arm_and_march(&a, Troops::new(0, 0, 3), b.center).await;
    h.warp_to(moving.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();

    let report = h.service.battles(a.id, 1).await.unwrap().remove(0);
    assert!(!report.attacker_wins);
    assert!(!report.tile_captured);
    assert_eq!(report.militia, Troops::new(4, 0, 0));
    assert!(report.fortification_percent >= 50);
    assert_eq!(h.owner(b.center).await, Some(b.id.as_uuid()));
    assert!(h.service.list_armies(a.id).await.unwrap().is_empty());

    let defenders = h.service.list_armies(b.id).await.unwrap();
    assert_eq!(defenders.len(), 1);
    assert_eq!(defenders[0].id, guard.id);
    assert!(defenders[0].troops.spearmen >= 7);
}

#[tokio::test]
async fn concurrent_resolution_applies_each_battle_once() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let target = h.reachable_tile(a.center, &b);
    h.war(&a, &b).await;
    let moving = h.arm_and_march(&a, Troops::new(0, 0, 10), target).await;
    h.warp_to(moving.arrives_at.unwrap());

    let mut tasks = Vec::new();
    for _ in 0..6 {
        let service = h.service.clone();
        tasks.push(tokio::spawn(
            async move { service.resolve_due_arrivals().await },
        ));
    }
    for task in tasks {
        task.await.unwrap().unwrap();
    }

    assert_eq!(
        h.count(
            "SELECT count(*) FROM battles WHERE attacker_player_id = $1",
            a.id.as_uuid()
        )
        .await,
        1
    );
    assert_eq!(
        h.count(
            "SELECT count(*) FROM game_events WHERE player_id = $1 AND event_type = 'battle.resolved'",
            b.id.as_uuid()
        )
        .await,
        1
    );
    assert_eq!(h.owner(target).await, Some(b.id.as_uuid()));
}

#[tokio::test]
async fn contested_tile_resolves_in_arrival_order() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;
    let target = h.reachable_tile(a.center, &b);
    if pathfinding::find_path(
        &WorldConfig::default(),
        c.center,
        target,
        h.military.max_move_distance,
        h.military.seconds_per_tile,
        200,
    )
    .is_none()
    {
        eprintln!("third player cannot reach the contested tile; skipping");
        return;
    }

    h.war(&a, &b).await;
    h.war(&c, &b).await;
    let first = h.arm_and_march(&a, Troops::new(0, 0, 10), target).await;
    let second = h.arm_and_march(&c, Troops::new(0, 0, 10), target).await;
    h.warp_to(first.arrives_at.unwrap().max(second.arrives_at.unwrap()));

    let mut tasks = Vec::new();
    for _ in 0..4 {
        let service = h.service.clone();
        tasks.push(tokio::spawn(
            async move { service.resolve_due_arrivals().await },
        ));
    }
    for task in tasks {
        task.await.unwrap().unwrap();
    }

    let (battles,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM battles WHERE world_id = $1 AND q = $2 AND r = $3")
            .bind(h.service.record().id)
            .bind(target.q)
            .bind(target.r)
            .fetch_one(&h.pool)
            .await
            .unwrap();
    assert_eq!(battles, 2, "both arrivals are resolved exactly once");

    let (open,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM territory_ownership o JOIN world_tiles t ON t.id = o.tile_id \
         WHERE t.world_id = $1 AND t.q = $2 AND t.r = $3 AND o.released_at IS NULL",
    )
    .bind(h.service.record().id)
    .bind(target.q)
    .bind(target.r)
    .fetch_one(&h.pool)
    .await
    .unwrap();
    assert_eq!(open, 1, "exactly one current owner in the ledger");

    let (first_winner,): (Uuid,) = sqlx::query_as(
        "SELECT attacker_player_id FROM battles WHERE world_id = $1 AND q = $2 AND r = $3 \
         ORDER BY occurred_at, id LIMIT 1",
    )
    .bind(h.service.record().id)
    .bind(target.q)
    .bind(target.r)
    .fetch_one(&h.pool)
    .await
    .unwrap();
    let earlier = if first.arrives_at <= second.arrives_at {
        a.id
    } else {
        c.id
    };
    assert_eq!(first_winner, earlier.as_uuid());
}

#[tokio::test]
async fn starving_armies_desert_until_the_food_bill_is_paid() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    h.set_amounts(a.id, 1_000, 1_000, 1_000, 1_000).await;
    h.service
        .recruit_trained(a.id, None, Troops::new(0, 0, 10))
        .await
        .unwrap();
    h.set_amounts(a.id, 0, 1_000, 1_000, 1_000).await;

    h.clock.advance(TimeDelta::hours(3) + TimeDelta::seconds(5));
    let snapshot = h.service.economy_snapshot(a.id).await.unwrap();
    let armies = h.service.list_armies(a.id).await.unwrap();
    assert_eq!(armies[0].troops.cavalry, 7, "10 -> 9 -> 8 -> 7");
    assert_eq!(snapshot.stocks[ResourceKind::Food.index()].amount, 0);
    assert_eq!(
        h.count(
            "SELECT count(*) FROM game_events WHERE player_id = $1 AND event_type = 'army.deserted'",
            a.id.as_uuid()
        )
        .await,
        3
    );

    h.clock.advance(TimeDelta::hours(120));
    let after = h.service.economy_snapshot(a.id).await.unwrap();
    assert!(h.service.list_armies(a.id).await.unwrap().is_empty());
    assert_eq!(
        after.stocks[ResourceKind::Food.index()].production_per_hour,
        0,
        "no army, no food bill"
    );

    h.clock.advance(TimeDelta::hours(1));
    let fed = h.service.economy_snapshot(a.id).await.unwrap();
    assert_eq!(fed.stocks[ResourceKind::Food.index()].amount, 0);
}

#[tokio::test]
async fn battles_on_different_tiles_resolve_independently() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;
    let for_a: Vec<_> = b
        .granted
        .iter()
        .copied()
        .filter(|tile| *tile != b.center && h.can_reach(a.center, *tile))
        .collect();
    let for_c: Vec<_> = b
        .granted
        .iter()
        .copied()
        .filter(|tile| *tile != b.center && h.can_reach(c.center, *tile))
        .collect();
    let Some((first, second)) = for_a
        .iter()
        .find_map(|x| for_c.iter().find(|y| *y != x).map(|y| (*x, *y)))
    else {
        eprintln!("no distinct reachable tiles; skipping");
        return;
    };

    h.war(&a, &b).await;
    h.war(&c, &b).await;
    let gold_before = h.amount(b.id, ResourceKind::Gold).await;
    let march_a = h.arm_and_march(&a, Troops::new(0, 0, 10), first).await;
    let march_c = h.arm_and_march(&c, Troops::new(0, 0, 10), second).await;
    h.warp_to(march_a.arrives_at.unwrap().max(march_c.arrives_at.unwrap()));

    let mut tasks = Vec::new();
    for _ in 0..8 {
        let service = h.service.clone();
        tasks.push(tokio::spawn(
            async move { service.resolve_due_arrivals().await },
        ));
    }
    for task in tasks {
        task.await.unwrap().unwrap();
    }

    assert_eq!(h.owner(first).await, Some(b.id.as_uuid()));
    assert_eq!(h.owner(second).await, Some(b.id.as_uuid()));
    let mut taken = 0;
    for player in [a.id, c.id] {
        let reports = h.service.battles(player, 5).await.unwrap();
        assert_eq!(reports.len(), 1);
        taken += reports[0].plunder[ResourceKind::Gold.index()];
    }
    assert_eq!(
        h.amount(b.id, ResourceKind::Gold).await,
        gold_before - taken,
        "plunder is conserved"
    );
}
