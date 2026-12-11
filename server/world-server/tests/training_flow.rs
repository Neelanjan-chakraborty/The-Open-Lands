//! Live PostgreSQL verification of the training queue, army merging, ruin and
//! repair, and population growth. Skipped unless `DATABASE_URL` is set.

mod common;

use chrono::TimeDelta;
use common::{RecruitTrained, harness_with};
use tol_config::TerritoryConfig;
use tol_core::{hex, training};
use tol_model::{AxialCoord, BuildingKind, QueueKind, ResourceKind, Troops, UnitKind};
use tol_world::{Clock, EconomyError, MilitaryError};
use uuid::Uuid;

async fn building_at(
    h: &common::Harness,
    player: tol_model::PlayerId,
    kind: BuildingKind,
) -> AxialCoord {
    let snapshot = h.service.economy_snapshot(player).await.unwrap();
    let building = snapshot
        .buildings
        .iter()
        .find(|b| b.kind == kind)
        .expect("training building");
    AxialCoord::new(building.q, building.r)
}

#[tokio::test]
async fn batches_queue_centrally_and_muster_beside_their_own_building() {
    let Some(h) = harness_with(TerritoryConfig::default()).await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let a = h.open_player().await;
    h.service.add_training_buildings(a.id).await;
    h.set_amounts(a.id, 5_000, 5_000, 5_000, 5_000).await;
    let batch = h.military.batch_size;

    let spear = h.service.train(a.id, UnitKind::Spearman, 1).await.unwrap();
    let cav = h.service.train(a.id, UnitKind::Cavalry, 1).await.unwrap();
    assert_eq!(cav.queue.len(), 2, "one central queue for every kind");
    assert_eq!(spear.queue[0].troops, batch);
    assert_eq!(
        cav.queue[1].starts_at, cav.queue[0].completes_at,
        "batches run back to back"
    );
    let spear_seconds = training::batch_seconds(&h.military, UnitKind::Spearman, 1);
    assert_eq!(
        (cav.queue[0].completes_at - cav.queue[0].starts_at).num_seconds(),
        spear_seconds
    );
    assert!(
        h.service.list_armies(a.id).await.unwrap().is_empty(),
        "nothing is instant"
    );

    // The first batch finishes: one army, beside the barracks.
    h.warp_to(cav.queue[0].completes_at);
    let armies = h.service.list_armies(a.id).await.unwrap();
    assert_eq!(armies.len(), 1);
    assert_eq!(armies[0].troops, Troops::of(UnitKind::Spearman, batch));
    let barracks = building_at(&h, a.id, BuildingKind::Barracks).await;
    assert_eq!(
        hex::distance(armies[0].coord, barracks),
        1,
        "musters next to its building"
    );

    // The scheduler path completes the second one with nobody acting.
    h.warp_to(cav.queue[1].completes_at);
    assert!(h.service.complete_training_for_all(100).await.unwrap() >= 1);
    let armies = h.service.list_armies(a.id).await.unwrap();
    let cavalry = armies
        .iter()
        .find(|army| army.troops.cavalry == batch)
        .expect("cavalry army");
    let stable = building_at(&h, a.id, BuildingKind::Stable).await;
    assert_eq!(hex::distance(cavalry.coord, stable), 1);
    let queue = h.service.training_queue(a.id).await.unwrap();
    assert!(queue.queue.is_empty());
}

#[tokio::test]
async fn the_queue_is_bounded_counts_supply_and_refunds_on_cancel() {
    let Some(h) = harness_with(TerritoryConfig::default()).await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let a = h.open_player().await;
    assert!(matches!(
        h.service.train(a.id, UnitKind::Spearman, 1).await,
        Err(MilitaryError::NeedsTrainingBuilding)
    ));
    h.service.add_training_buildings(a.id).await;
    h.set_amounts(a.id, 1_000, 1_000, 1_000, 1_000).await;

    // Supply: level 1 cap is base + one level; queued troops count against it.
    let cap = h.military.supply_cap(1);
    let fits = cap / i64::from(h.military.batch_size);
    let fits = i32::try_from(fits.min(h.military.training_slots(1))).unwrap();
    h.service
        .train(a.id, UnitKind::Spearman, fits)
        .await
        .unwrap();
    let full = h.service.train(a.id, UnitKind::Spearman, 1).await;
    assert!(
        matches!(
            full,
            Err(MilitaryError::SupplyExceeded | MilitaryError::TrainingQueueFull)
        ),
        "{full:?}"
    );

    let before = h.amount(a.id, ResourceKind::Gold).await;
    let queue = h.service.training_queue(a.id).await.unwrap();
    let first = queue.queue[0].clone();
    let after_cancel = h.service.cancel_training(a.id, first.id).await.unwrap();
    assert_eq!(
        h.amount(a.id, ResourceKind::Gold).await,
        before + first.cost.gold,
        "a cancelled batch is refunded in full"
    );
    assert_eq!(after_cancel.queue.len(), queue.queue.len() - 1);
    assert_eq!(
        after_cancel.queue[0].starts_at,
        h.clock.now(),
        "the next batch moves up"
    );
    assert!(matches!(
        h.service.cancel_training(a.id, Uuid::now_v7()).await,
        Err(MilitaryError::TrainingBatchNotFound)
    ));
}

#[tokio::test]
async fn idle_armies_on_one_tile_merge() {
    let Some(h) = harness_with(TerritoryConfig::default()).await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let a = h.open_player().await;
    h.set_amounts(a.id, 5_000, 5_000, 5_000, 5_000).await;
    let first = h
        .service
        .recruit_trained(a.id, None, Troops::new(3, 0, 0))
        .await
        .unwrap()
        .army;
    let second = h
        .service
        .recruit(a.id, None, Troops::new(0, 2, 0))
        .await
        .unwrap()
        .army;
    assert!(matches!(
        h.service.merge_armies(a.id, first.id, first.id).await,
        Err(MilitaryError::CannotMerge)
    ));
    let merged = h
        .service
        .merge_armies(a.id, second.id, first.id)
        .await
        .unwrap();
    assert_eq!(merged.id, first.id);
    assert_eq!(merged.troops, Troops::new(3, 2, 0));
    let armies = h.service.list_armies(a.id).await.unwrap();
    assert_eq!(armies.len(), 1);
}

#[tokio::test]
async fn a_neglected_damaged_building_falls_into_ruin_and_can_be_repaired() {
    let Some(h) = harness_with(TerritoryConfig::default()).await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let a = h.open_player().await;
    h.service.add_training_buildings(a.id).await;
    h.set_amounts(a.id, 5_000, 5_000, 5_000, 5_000).await;
    let barracks = building_at(&h, a.id, BuildingKind::Barracks).await;
    sqlx::query(
        "UPDATE buildings SET condition = 'damaged', damaged_since = $2 \
         WHERE player_id = $1 AND kind = $3",
    )
    .bind(a.id.as_uuid())
    .bind(h.clock.now())
    .bind(BuildingKind::Barracks.code())
    .execute(&h.pool)
    .await
    .unwrap();

    let snapshot = h.service.economy_snapshot(a.id).await.unwrap();
    let damaged = snapshot
        .buildings
        .iter()
        .find(|b| b.kind == BuildingKind::Barracks)
        .unwrap();
    assert!(damaged.damaged && !damaged.ruined);

    h.clock.advance(TimeDelta::hours(49));
    assert!(h.service.ruin_neglected_for_all(100).await.unwrap() >= 1);
    let snapshot = h.service.economy_snapshot(a.id).await.unwrap();
    let ruin = snapshot
        .buildings
        .iter()
        .find(|b| b.kind == BuildingKind::Barracks)
        .unwrap()
        .clone();
    assert!(ruin.ruined, "48 hours of neglect ruins it");
    assert!(matches!(
        h.service.train(a.id, UnitKind::Spearman, 1).await,
        Err(MilitaryError::NeedsTrainingBuilding)
    ));

    let farm = snapshot.buildings.iter().find(|b| !b.damaged).map(|b| b.id);
    if let Some(intact) = farm {
        assert!(matches!(
            h.service.queue_repair(a.id, intact).await,
            Err(EconomyError::NotDamaged)
        ));
    }

    let repair = h.service.queue_repair(a.id, ruin.id).await.unwrap();
    assert_eq!(repair.item.kind, QueueKind::Repair);
    assert!(matches!(
        h.service.queue_repair(a.id, ruin.id).await,
        Err(EconomyError::AlreadyQueued)
    ));
    h.warp_to(repair.item.completes_at);
    let snapshot = h.service.economy_snapshot(a.id).await.unwrap();
    let repaired = snapshot
        .buildings
        .iter()
        .find(|b| b.kind == BuildingKind::Barracks)
        .unwrap();
    assert!(!repaired.damaged && !repaired.ruined);
    assert_eq!(AxialCoord::new(repaired.q, repaired.r), barracks);
    h.service.train(a.id, UnitKind::Spearman, 1).await.unwrap();
}

#[tokio::test]
async fn population_grows_toward_new_housing_over_time() {
    let Some(h) = harness_with(TerritoryConfig::default()).await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let a = h.open_player().await;
    h.set_amounts(a.id, 5_000, 5_000, 5_000, 5_000).await;
    let start = h.service.economy_snapshot(a.id).await.unwrap();
    assert_eq!(
        start.population, start.population_cap,
        "a new settlement starts full"
    );

    // More housing: people arrive over hours, not at once.
    sqlx::query("UPDATE settlements SET population = population - 4 WHERE player_id = $1")
        .bind(a.id.as_uuid())
        .execute(&h.pool)
        .await
        .unwrap();
    let low = h.service.economy_snapshot(a.id).await.unwrap();
    assert_eq!(low.population, start.population_cap - 4);
    let food = low.stocks[ResourceKind::Food.index()].production_per_hour;
    h.clock.advance(TimeDelta::hours(6));
    let later = h.service.economy_snapshot(a.id).await.unwrap();
    if food > 0 {
        assert!(
            later.population > low.population,
            "people move in while food is positive"
        );
    }
    assert!(later.population <= later.population_cap);
}
