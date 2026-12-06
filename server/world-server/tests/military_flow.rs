//! Live PostgreSQL verification of armies, movement, and combat.
//! Skipped unless `DATABASE_URL` is set. Time is driven by a `ManualClock`.

use std::sync::Arc;

use chrono::{DateTime, TimeDelta, Utc};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tol_config::{EconomyConfig, MilitaryConfig, WorldConfig};
use tol_core::{combat, economy::EconomyRejection, hex, pathfinding};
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
        siege_breaches_to_fall: 2,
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
    let clock = Arc::new(ManualClock::new(Utc::now()));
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
        let recruited = self.service.recruit(player.id, None, troops).await.unwrap();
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
async fn recruitment_costs_supply_and_upkeep() {
    let Some(h) = harness().await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let a = h.open_player().await;
    h.set_amounts(a.id, 500, 500, 500, 500).await;

    let recruited = h
        .service
        .recruit(a.id, Some("Vanguard".into()), Troops::new(5, 0, 0))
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
            h.service.recruit(a.id, None, bad).await,
            Err(MilitaryError::InvalidTroops)
        ));
    }
    assert!(matches!(
        h.service.recruit(a.id, None, Troops::new(16, 0, 0)).await,
        Err(MilitaryError::SupplyExceeded)
    ));

    h.set_amounts(a.id, 500, 500, 500, 0).await;
    assert!(matches!(
        h.service.recruit(a.id, None, Troops::new(1, 0, 0)).await,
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
        .recruit(a.id, None, Troops::new(3, 0, 0))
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
async fn conquest_updates_ownership_ledger_and_is_replayable() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let target = h.reachable_tile(a.center, &b);
    assert_eq!(h.owner(target).await, Some(b.id.as_uuid()));

    let b_before = [
        h.amount(b.id, ResourceKind::Food).await,
        h.amount(b.id, ResourceKind::Wood).await,
        h.amount(b.id, ResourceKind::Stone).await,
        h.amount(b.id, ResourceKind::Gold).await,
    ];
    let moving = h.arm_and_march(&a, Troops::new(0, 0, 10), target).await;
    let arrives = moving.arrives_at.unwrap();
    assert_eq!(
        h.owner(target).await,
        Some(b.id.as_uuid()),
        "not yet arrived"
    );

    h.warp_to(arrives);
    let armies = h.service.list_armies(a.id).await.unwrap();
    assert_eq!(armies.len(), 1);
    assert_eq!(armies[0].status, ArmyStatus::Idle);
    assert_eq!(armies[0].coord, target);
    assert_eq!(h.owner(target).await, Some(a.id.as_uuid()));

    let reports = h.service.battles(a.id, 10).await.unwrap();
    assert_eq!(reports.len(), 1);
    let report = &reports[0];
    assert!(report.attacker_wins && report.tile_captured);
    assert_eq!(report.attacker_troops, Troops::new(0, 0, 10));
    assert_eq!(h.service.battles(b.id, 10).await.unwrap().len(), 1);
    assert_eq!(
        h.service.battle(b.id, report.id).await.unwrap().id,
        report.id
    );

    let tile_id: (i64,) =
        sqlx::query_as("SELECT id FROM world_tiles WHERE world_id = $1 AND q = $2 AND r = $3")
            .bind(h.service.record().id)
            .bind(target.q)
            .bind(target.r)
            .fetch_one(&h.pool)
            .await
            .unwrap();
    let (open, released): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE released_at IS NULL), \
         count(*) FILTER (WHERE released_at IS NOT NULL) \
         FROM territory_ownership WHERE tile_id = $1",
    )
    .bind(tile_id.0)
    .fetch_one(&h.pool)
    .await
    .unwrap();
    assert_eq!((open, released), (1, 1));
    let (reason,): (String,) = sqlx::query_as(
        "SELECT claim_reason FROM territory_ownership WHERE tile_id = $1 AND released_at IS NULL",
    )
    .bind(tile_id.0)
    .fetch_one(&h.pool)
    .await
    .unwrap();
    assert_eq!(reason, "conquest");

    let take = |value: i64| value * h.military.plunder_percent / 100;
    assert_eq!(report.plunder[0], take(b_before[0]));
    assert_eq!(report.plunder[3], take(b_before[3]));
    assert_eq!(
        h.amount(b.id, ResourceKind::Gold).await,
        b_before[3] - report.plunder[3]
    );

    let input = combat::BattleInput {
        attacker: report.attacker_troops,
        defender: report.defender_troops,
        militia: report.militia,
        terrain_defense_percent: report.terrain_defense_percent,
        fortification_percent: report.fortification_percent,
        seed: report.seed.cast_unsigned(),
        variance_percent: report.variance_percent,
    };
    let replay = combat::resolve(&h.military, &input);
    assert_eq!(replay.attacker_strength, report.attacker_strength);
    assert_eq!(replay.defender_strength, report.defender_strength);
    assert_eq!(replay.attacker_wins, report.attacker_wins);
    assert_eq!(replay.attacker_loss_percent, report.attacker_loss_percent);

    let again = h.service.resolve_due_arrivals().await.unwrap();
    assert_eq!(again, 0, "an arrival never resolves twice");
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
        .recruit(b.id, Some("Guard".into()), Troops::new(8, 0, 0))
        .await
        .unwrap()
        .army;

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
            "SELECT count(*) FROM territory_ownership WHERE player_id = $1 \
             AND claim_reason = 'conquest'",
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
    assert_eq!(h.owner(target).await, Some(a.id.as_uuid()));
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
async fn repeated_sieges_raze_a_capital_and_it_can_be_refounded() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;
    if !h.can_reach(a.center, b.center) || !h.can_reach(c.center, b.center) {
        eprintln!("capital not reachable by both attackers; skipping");
        return;
    }
    let sieges = |reports: Vec<tol_model::BattleReport>| reports.into_iter().next().unwrap();

    let first = h.arm_and_march(&a, Troops::new(0, 0, 10), b.center).await;
    h.warp_to(first.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();
    let report = sieges(h.service.battles(a.id, 1).await.unwrap());
    assert!(report.attacker_wins && !report.settlement_fell && !report.tile_captured);
    assert_eq!(report.siege_breaches, 1);
    assert_eq!(h.owner(b.center).await, Some(b.id.as_uuid()));
    assert!(h.service.economy_snapshot(b.id).await.is_ok());

    let second = h.arm_and_march(&c, Troops::new(0, 0, 10), b.center).await;
    h.warp_to(second.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();
    let report = sieges(h.service.battles(c.id, 1).await.unwrap());
    assert!(report.settlement_fell && report.tile_captured);
    assert_eq!(report.siege_breaches, 2);
    assert_eq!(h.owner(b.center).await, Some(c.id.as_uuid()));
    assert_eq!(
        h.count(
            "SELECT count(*) FROM game_events WHERE player_id = $1 AND event_type = 'settlement.fell'",
            b.id.as_uuid()
        )
        .await,
        1
    );

    // The defender is not out of the game: the cart is unpacked on land they still hold.
    let camp = h.service.economy_snapshot(b.id).await.unwrap();
    assert!(camp.refuge_until.is_some(), "refuge bonuses are active");
    assert_eq!(camp.refuge_relocations, 1);
    assert_eq!(camp.settlement_level, 1);
    let settlement = h.service.settlement(b.id).await.unwrap().unwrap();
    assert_ne!(settlement.coord, b.center);
    assert_eq!(h.owner(settlement.coord).await, Some(b.id.as_uuid()));

    let (protected,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM world_tiles WHERE owner_player_id = $1 AND protected_until > $2",
    )
    .bind(b.id.as_uuid())
    .bind(h.clock.now())
    .fetch_one(&h.pool)
    .await
    .unwrap();
    assert!(protected >= 1, "survivors seek refuge behind protection");

    assert!(
        camp.stocks[ResourceKind::Wood.index()].amount >= 250 + 150,
        "care package"
    );
    let guard = h.service.list_armies(b.id).await.unwrap();
    assert_eq!(guard.len(), 1);
    assert_eq!(guard[0].name, "Refugee Guard");
    assert_eq!(guard[0].troops.spearmen, 6);
    assert_eq!(guard[0].coord, settlement.coord);

    // Discounted rebuilding: half the wood and half the time.
    let farm_tile = camp
        .buildings
        .first()
        .map(|b| AxialCoord::new(b.q, b.r))
        .into_iter()
        .chain(b.granted.iter().copied())
        .find(|tile| *tile != settlement.coord && *tile != b.center);
    let free_tile = farm_tile.and_then(|_| {
        b.granted
            .iter()
            .copied()
            .find(|tile| *tile != settlement.coord && *tile != b.center)
    });
    if let Some(tile) = free_tile
        && h.owner(tile).await == Some(b.id.as_uuid())
    {
        let wood_before = camp.stocks[ResourceKind::Wood.index()].amount;
        let queued = h
            .service
            .queue_build(b.id, tile, tol_model::BuildingKind::Farm)
            .await
            .unwrap();
        assert_eq!(
            queued.item.completes_at - queued.item.started_at,
            TimeDelta::seconds(60)
        );
        assert_eq!(
            queued.snapshot.stocks[ResourceKind::Wood.index()].amount,
            wood_before - 30
        );
        h.clock.advance(TimeDelta::seconds(90));
        let boosted = h.service.economy_snapshot(b.id).await.unwrap();
        let food_boosted = boosted.stocks[ResourceKind::Food.index()].production_per_hour;

        h.clock.advance(TimeDelta::hours(24 * 8));
        let later = h.service.economy_snapshot(b.id).await.unwrap();
        assert!(
            later.refuge_until.is_none(),
            "the bonuses end after the window"
        );
        assert!(
            later.stocks[ResourceKind::Food.index()].production_per_hour < food_boosted,
            "production bonus is gone: boosted {food_boosted}, later {}, buildings {:?}",
            later.stocks[ResourceKind::Food.index()].production_per_hour,
            later.buildings
        );
    }

    // The cart: one free move of the capital, then no more.
    let spare = b.granted.iter().copied().find(|tile| {
        *tile != settlement.coord && *tile != b.center && *tile != free_tile.unwrap_or(b.center)
    });
    if h.service
        .economy_snapshot(b.id)
        .await
        .unwrap()
        .refuge_until
        .is_none()
    {
        assert!(matches!(
            h.service
                .relocate_settlement(b.id, spare.unwrap_or(b.center))
                .await,
            Err(EconomyError::RelocationUnavailable)
        ));
    }
}

#[tokio::test]
async fn the_cart_moves_the_capital_once() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;
    if !h.can_reach(a.center, b.center) || !h.can_reach(c.center, b.center) {
        return;
    }
    for attacker in [&a, &c] {
        let march = h
            .arm_and_march(attacker, Troops::new(0, 0, 10), b.center)
            .await;
        h.warp_to(march.arrives_at.unwrap());
        h.service.resolve_due_arrivals().await.unwrap();
    }
    let camp = h.service.settlement(b.id).await.unwrap().unwrap().coord;
    let owned = |tile: &&AxialCoord| **tile != camp && **tile != b.center;
    let target = b.granted.iter().filter(owned).copied().next();
    let Some(target) = target else {
        return;
    };

    assert!(matches!(
        h.service
            .relocate_settlement(b.id, AxialCoord::new(target.q + 500, target.r))
            .await,
        Err(EconomyError::InvalidLocation | EconomyError::TileNotOwned)
    ));
    assert!(matches!(
        h.service.relocate_settlement(b.id, camp).await,
        Err(EconomyError::TileOccupied)
    ));
    let moved = h.service.relocate_settlement(b.id, target).await.unwrap();
    assert_eq!(moved.refuge_relocations, 0);
    assert_eq!(
        h.service.settlement(b.id).await.unwrap().unwrap().coord,
        target
    );
    assert!(matches!(
        h.service.relocate_settlement(b.id, camp).await,
        Err(EconomyError::RelocationUnavailable)
    ));
}

#[tokio::test]
async fn a_player_left_with_no_land_can_found_a_new_capital_and_keeps_their_wealth() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;
    if !h.can_reach(a.center, b.center) || !h.can_reach(c.center, b.center) {
        return;
    }
    sqlx::query(
        "UPDATE world_tiles SET owner_player_id = NULL WHERE owner_player_id = $1 \
         AND NOT (q = $2 AND r = $3)",
    )
    .bind(b.id.as_uuid())
    .bind(b.center.q)
    .bind(b.center.r)
    .execute(&h.pool)
    .await
    .unwrap();
    let gold_before = h.amount(b.id, ResourceKind::Gold).await;

    for attacker in [&a, &c] {
        let march = h
            .arm_and_march(attacker, Troops::new(0, 0, 10), b.center)
            .await;
        h.warp_to(march.arrives_at.unwrap());
        h.service.resolve_due_arrivals().await.unwrap();
    }

    assert!(h.service.settlement(b.id).await.unwrap().is_none());
    assert!(matches!(
        h.service.economy_snapshot(b.id).await,
        Err(EconomyError::SettlementNotFound)
    ));
    let (gold, refuge): (i64, Option<DateTime<Utc>>) = sqlx::query_as(
        "SELECT (SELECT amount FROM player_resources WHERE player_id = $1 AND resource = 3), \
         refuge_until FROM players WHERE id = $1",
    )
    .bind(b.id.as_uuid())
    .fetch_one(&h.pool)
    .await
    .unwrap();
    assert!(
        gold >= gold_before - 2 * (gold_before / 5) - 1,
        "wealth is kept"
    );
    assert!(refuge.is_some());

    let reborn = h
        .service
        .found_settlement(
            b.id,
            "Phoenix".into(),
            None,
            h.clock.now() + TimeDelta::hours(72),
        )
        .await
        .expect("a fallen player can found a new capital");
    assert_ne!(reborn.settlement.coord, b.center);
    let snapshot = h.service.economy_snapshot(b.id).await.unwrap();
    assert!(
        snapshot.refuge_until.is_some(),
        "comeback bonuses still apply"
    );
}

#[tokio::test]
async fn old_breaches_fade_before_a_settlement_falls() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;
    if !h.can_reach(a.center, b.center) || !h.can_reach(c.center, b.center) {
        return;
    }

    let first = h.arm_and_march(&a, Troops::new(0, 0, 10), b.center).await;
    h.warp_to(first.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();

    h.clock
        .advance(TimeDelta::seconds(h.military.siege_decay_seconds + 60));
    let second = h.arm_and_march(&c, Troops::new(0, 0, 10), b.center).await;
    h.warp_to(second.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();

    let report = h.service.battles(c.id, 1).await.unwrap().remove(0);
    assert!(report.attacker_wins);
    assert!(!report.settlement_fell, "the first breach had faded");
    assert_eq!(report.siege_breaches, 1);
    assert_eq!(h.owner(b.center).await, Some(b.id.as_uuid()));
}

#[tokio::test]
async fn starving_armies_desert_until_the_food_bill_is_paid() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    h.set_amounts(a.id, 1_000, 1_000, 1_000, 1_000).await;
    h.service
        .recruit(a.id, None, Troops::new(0, 0, 10))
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

    assert_eq!(h.owner(first).await, Some(a.id.as_uuid()));
    assert_eq!(h.owner(second).await, Some(c.id.as_uuid()));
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
