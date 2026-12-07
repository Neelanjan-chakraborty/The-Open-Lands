//! Live PostgreSQL economy verification. Skipped unless `DATABASE_URL` is set.

use sqlx::{PgPool, postgres::PgPoolOptions};
use std::sync::Arc;
use tol_config::{EconomyConfig, WorldConfig};
use tol_core::{economy::EconomyRejection, hex};
use tol_model::{AxialCoord, BuildingKind, PlayerId, QueueKind, ResourceKind};

use chrono::TimeDelta;
use tol_world::{EconomyError, ManualClock, WorldService, ensure_world};
use uuid::Uuid;

struct Harness {
    pool: PgPool,
    service: WorldService,
    clock: Arc<ManualClock>,
    player: PlayerId,
    center: AxialCoord,
}

async fn harness(economy: EconomyConfig) -> Option<Harness> {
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

    let world = ensure_world(
        &pool,
        &format!("test-{}", Uuid::new_v4()),
        &WorldConfig::default(),
    )
    .await
    .expect("world");
    let clock = Arc::new(ManualClock::new(chrono::Utc::now()));
    let service = WorldService::new(pool.clone(), world.clone(), economy).with_clock(clock.clone());

    let user = Uuid::now_v7();
    let player = PlayerId::new();
    sqlx::query(
        "INSERT INTO users (id, username, username_lower, password_hash) VALUES ($1, $2, $2, 'x')",
    )
    .bind(user)
    .bind(format!("u{}", user.simple()))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO players (id, user_id, world_id, display_name, civilization) \
         VALUES ($1, $2, $3, 'Tester', 'Test')",
    )
    .bind(player.as_uuid())
    .bind(user)
    .bind(world.id)
    .execute(&pool)
    .await
    .unwrap();

    let outcome = service
        .found_settlement(
            player,
            "Testville".to_string(),
            None,
            chrono::Utc::now() + chrono::TimeDelta::hours(72),
        )
        .await
        .expect("found settlement");

    Some(Harness {
        pool,
        service,
        clock,
        player,
        center: outcome.settlement.coord,
    })
}

impl Harness {
    fn tile(&self, index: usize) -> AxialCoord {
        hex::neighbors(self.center)[index]
    }

    async fn warp(&self, seconds: f64) {
        self.clock
            .advance(TimeDelta::milliseconds((seconds * 1_000.0) as i64));
    }

    async fn set_amounts(&self, food: i64, wood: i64, stone: i64, gold: i64) {
        self.service.economy_snapshot(self.player).await.unwrap();
        for (kind, amount) in [
            (ResourceKind::Food, food),
            (ResourceKind::Wood, wood),
            (ResourceKind::Stone, stone),
            (ResourceKind::Gold, gold),
        ] {
            sqlx::query(
                "UPDATE player_resources SET amount = $3 WHERE player_id = $1 AND resource = $2",
            )
            .bind(self.player.as_uuid())
            .bind(kind.code())
            .bind(amount)
            .execute(&self.pool)
            .await
            .unwrap();
        }
    }

    async fn events(&self, event_type: &str) -> i64 {
        let (count,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM game_events WHERE player_id = $1 AND event_type = $2",
        )
        .bind(self.player.as_uuid())
        .bind(event_type)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        count
    }
}

fn amount(snapshot: &tol_world::EconomySnapshot, kind: ResourceKind) -> i64 {
    snapshot.stocks[kind.index()].amount
}

#[tokio::test]
async fn build_complete_collect_and_upgrade_flow() {
    let Some(h) = harness(EconomyConfig::default()).await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };

    let queued = h
        .service
        .queue_build(h.player, h.tile(0), BuildingKind::Farm)
        .await
        .unwrap();
    assert_eq!(queued.item.kind, QueueKind::Build);
    assert_eq!(amount(&queued.snapshot, ResourceKind::Wood), 190);
    assert_eq!(queued.snapshot.queue.len(), 1);
    assert!(queued.snapshot.buildings.is_empty());

    h.warp(60.0).await;
    let still_building = h.service.economy_snapshot(h.player).await.unwrap();
    assert_eq!(still_building.queue.len(), 1);

    h.warp(100.0).await;
    let done = h.service.economy_snapshot(h.player).await.unwrap();
    assert!(done.queue.is_empty());
    assert_eq!(done.buildings.len(), 1);
    assert_eq!(h.events("building.completed").await, 1);
    let food_rate = done.stocks[ResourceKind::Food.index()].production_per_hour;
    assert!(food_rate > 0);

    h.set_amounts(900, 900, 900, 900).await;
    let upgrade_early = h.service.queue_upgrade_settlement(h.player).await;
    assert!(
        matches!(
            upgrade_early,
            Err(EconomyError::Rejected(EconomyRejection::RequirementUnmet))
        ),
        "{upgrade_early:?}"
    );

    let food_before = amount(&done, ResourceKind::Food);
    h.warp(7_200.0).await;
    let collected = h.service.collect(h.player).await.unwrap();
    assert!(collected.gained.food >= 2 * food_rate - 2);
    assert_eq!(h.events("economy.collected").await, 1);
    assert!(amount(&collected.snapshot, ResourceKind::Food) > food_before);
    assert!(
        collected.snapshot.stocks[0].amount <= collected.snapshot.stocks[0].capacity,
        "accrual must clamp to capacity"
    );

    h.service
        .queue_build(h.player, h.tile(2), BuildingKind::House)
        .await
        .unwrap();
    h.warp(200.0).await;
    h.service
        .queue_build(h.player, h.tile(4), BuildingKind::Lumberyard)
        .await
        .unwrap();
    h.warp(400.0).await;
    let upgrade = h.service.queue_upgrade_settlement(h.player).await.unwrap();
    assert_eq!(upgrade.item.target_level, 2);
    h.warp(1_000.0).await;
    let upgraded = h.service.economy_snapshot(h.player).await.unwrap();
    assert_eq!(upgraded.settlement_level, 2);
    assert_eq!(upgraded.buildings.len(), 3);
    assert_eq!(h.events("settlement.upgraded").await, 1);
    assert!(h.events("building.queued").await >= 3);

    let farm = upgraded
        .buildings
        .iter()
        .find(|building| building.kind == BuildingKind::Farm)
        .unwrap()
        .id;
    h.set_amounts(900, 900, 900, 900).await;
    h.service
        .queue_upgrade_building(h.player, farm)
        .await
        .unwrap();
    let repeat = h.service.queue_upgrade_building(h.player, farm).await;
    assert!(matches!(repeat, Err(EconomyError::AlreadyQueued)));
}

#[tokio::test]
async fn cancel_refunds_and_blocks_completed_items() {
    let Some(h) = harness(EconomyConfig::default()).await else {
        return;
    };
    let queued = h
        .service
        .queue_build(h.player, h.tile(0), BuildingKind::Farm)
        .await
        .unwrap();
    let cancelled = h
        .service
        .cancel_construction(h.player, queued.item.id)
        .await
        .unwrap();
    assert_eq!(cancelled.refunded.wood, 30);
    assert_eq!(amount(&cancelled.snapshot, ResourceKind::Wood), 220);
    assert!(cancelled.snapshot.queue.is_empty());
    assert_eq!(h.events("construction.cancelled").await, 1);

    let again = h
        .service
        .cancel_construction(h.player, queued.item.id)
        .await;
    assert!(matches!(again, Err(EconomyError::QueueItemNotCancellable)));

    let queued = h
        .service
        .queue_build(h.player, h.tile(0), BuildingKind::Farm)
        .await
        .unwrap();
    h.warp(500.0).await;
    let late = h
        .service
        .cancel_construction(h.player, queued.item.id)
        .await;
    assert!(matches!(late, Err(EconomyError::QueueItemNotCancellable)));
}

#[tokio::test]
async fn concurrent_builds_cannot_overspend() {
    let economy = EconomyConfig {
        max_queue_items: 10,
        ..EconomyConfig::default()
    };
    let Some(h) = harness(economy).await else {
        return;
    };
    h.set_amounts(0, 60, 20, 0).await;

    let mut tasks = Vec::new();
    for index in 0..6 {
        let service = h.service.clone();
        let player = h.player;
        let coord = h.tile(index);
        tasks.push(tokio::spawn(async move {
            service.queue_build(player, coord, BuildingKind::Farm).await
        }));
    }
    let mut ok = 0;
    for task in tasks {
        match task.await.unwrap() {
            Ok(_) => ok += 1,
            Err(EconomyError::Rejected(
                EconomyRejection::InsufficientResources | EconomyRejection::InsufficientPopulation,
            ))
            | Err(EconomyError::TooClose) => {}
            Err(other) => panic!("unexpected error: {other:?}"),
        }
    }
    assert_eq!(ok, 1);

    let snapshot = h.service.economy_snapshot(h.player).await.unwrap();
    assert_eq!(amount(&snapshot, ResourceKind::Wood), 0);
    assert_eq!(amount(&snapshot, ResourceKind::Stone), 0);
    assert_eq!(snapshot.queue.len(), 1);
}

#[tokio::test]
async fn concurrent_settles_complete_each_item_once() {
    let Some(h) = harness(EconomyConfig::default()).await else {
        return;
    };
    h.service
        .queue_build(h.player, h.tile(0), BuildingKind::Farm)
        .await
        .unwrap();
    h.warp(1_000.0).await;

    let mut tasks = Vec::new();
    for _ in 0..8 {
        let service = h.service.clone();
        let player = h.player;
        tasks.push(tokio::spawn(async move {
            service.economy_snapshot(player).await
        }));
    }
    for task in tasks {
        task.await.unwrap().unwrap();
    }

    let (buildings,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM buildings WHERE player_id = $1")
            .bind(h.player.as_uuid())
            .fetch_one(&h.pool)
            .await
            .unwrap();
    assert_eq!(buildings, 1);
    assert_eq!(h.events("building.completed").await, 1);

    let restarted = WorldService::new(
        h.pool.clone(),
        h.service.record().clone(),
        EconomyConfig::default(),
    )
    .with_clock(h.clock.clone());
    let after = restarted.economy_snapshot(h.player).await.unwrap();
    assert_eq!(after.buildings.len(), 1);
    assert!(after.queue.is_empty());
}

#[tokio::test]
async fn placement_rules_are_enforced() {
    let Some(h) = harness(EconomyConfig::default()).await else {
        return;
    };
    let on_settlement = h
        .service
        .queue_build(h.player, h.center, BuildingKind::Farm)
        .await;
    assert!(matches!(on_settlement, Err(EconomyError::TileOccupied)));

    let far = AxialCoord::new(h.center.q + 20, h.center.r);
    let unowned = h
        .service
        .queue_build(h.player, far, BuildingKind::Farm)
        .await;
    assert!(
        matches!(
            unowned,
            Err(EconomyError::TileNotOwned | EconomyError::InvalidLocation)
        ),
        "{unowned:?}"
    );

    h.service
        .queue_build(h.player, h.tile(0), BuildingKind::Farm)
        .await
        .unwrap();
    let twice = h
        .service
        .queue_build(h.player, h.tile(0), BuildingKind::Quarry)
        .await;
    assert!(matches!(twice, Err(EconomyError::TileOccupied)));
    let crowded = h
        .service
        .queue_build(h.player, h.tile(1), BuildingKind::House)
        .await;
    assert!(
        matches!(crowded, Err(EconomyError::TooClose)),
        "buildings need an empty tile between them: {crowded:?}"
    );

    h.service
        .queue_build(h.player, h.tile(2), BuildingKind::Quarry)
        .await
        .unwrap();
    let full = h
        .service
        .queue_build(h.player, h.tile(4), BuildingKind::House)
        .await;
    assert!(matches!(
        full,
        Err(EconomyError::Rejected(EconomyRejection::QueueFull))
    ));
}

#[tokio::test]
async fn demolish_refunds_and_allows_storage_overflow() {
    let Some(h) = harness(EconomyConfig::default()).await else {
        return;
    };
    h.service
        .queue_build(h.player, h.tile(0), BuildingKind::Storehouse)
        .await
        .unwrap();
    h.warp(400.0).await;
    let built = h.service.economy_snapshot(h.player).await.unwrap();
    assert_eq!(built.stocks[0].capacity, 1_500);
    let storehouse = built.buildings[0].id;

    h.set_amounts(1_400, 1_400, 300, 0).await;
    h.service
        .queue_build(h.player, h.tile(2), BuildingKind::Farm)
        .await
        .unwrap();
    h.warp(200.0).await;
    let busy = h
        .service
        .queue_upgrade_building(h.player, storehouse)
        .await
        .unwrap();
    assert!(matches!(
        h.service.demolish_building(h.player, storehouse).await,
        Err(EconomyError::BuildingBusy)
    ));
    h.service
        .cancel_construction(h.player, busy.item.id)
        .await
        .unwrap();

    let demolished = h
        .service
        .demolish_building(h.player, storehouse)
        .await
        .unwrap();
    assert_eq!(demolished.refunded.wood, 40);
    assert_eq!(demolished.snapshot.stocks[0].capacity, 1_000);
    assert!(
        amount(&demolished.snapshot, ResourceKind::Food) >= 1_400,
        "overflow is kept"
    );
    assert!(
        demolished
            .snapshot
            .buildings
            .iter()
            .all(|b| b.id != storehouse)
    );
    assert_eq!(h.events("building.demolished").await, 1);

    h.warp(7_200.0).await;
    let later = h.service.economy_snapshot(h.player).await.unwrap();
    assert!(
        amount(&later, ResourceKind::Food) <= 1_400 + 1,
        "overflow does not grow while above capacity"
    );
}
