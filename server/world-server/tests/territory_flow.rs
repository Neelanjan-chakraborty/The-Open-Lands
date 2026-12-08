//! Live PostgreSQL verification of homelands, provinces, sieges, capture,
//! recovery, history, and integrity. Skipped unless `DATABASE_URL` is set.

mod common;
use common::RecruitTrained;

use std::{collections::HashSet, sync::Mutex};

use chrono::TimeDelta;
use common::{harness, harness_with};
use serde_json::Value;
use tol_config::TerritoryConfig;
use tol_core::province;
use tol_model::{ProvinceStatus, ResourceKind, SiegeKind, SiegeStatus, Troops};
use tol_world::{Clock, ConquestError, OutboxSink};
use uuid::Uuid;

fn quick() -> TerritoryConfig {
    TerritoryConfig {
        pressure_threshold: 2,
        ..TerritoryConfig::default()
    }
}

#[tokio::test]
async fn homelands_are_marked_permanent_and_recorded() {
    let Some(h) = harness().await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let a = h.open_player().await;

    let homeland = h.service.homeland(a.id).await.unwrap();
    assert_eq!(homeland.tiles.len(), a.granted.len());
    assert!(homeland.tiles.contains(&a.center));

    for statement in [
        "UPDATE world_tiles SET owner_player_id = NULL WHERE owner_player_id = $1",
        "UPDATE world_tiles SET tile_class = 'frontier' WHERE owner_player_id = $1",
    ] {
        let error = sqlx::query(statement)
            .bind(a.id.as_uuid())
            .execute(&h.pool)
            .await
            .expect_err("the database itself refuses to move a homeland");
        assert!(error.to_string().contains("homeland"), "{error}");
    }

    let view = h
        .service
        .province_view(province::province_of(a.center))
        .await
        .unwrap();
    assert_eq!(view.status, ProvinceStatus::Settled);
    assert_eq!(view.controller, Some(a.id.as_uuid()));

    let history = h
        .service
        .chronicle_entries(Some(a.id.as_uuid()), None, None, 20)
        .await
        .unwrap();
    assert!(
        history.iter().any(|entry| entry.kind == "homeland_founded"
            && entry.narrative.contains("permanent homeland"))
    );

    assert!(matches!(
        h.service.abandon_tile(a.id, a.center).await,
        Err(ConquestError::HomelandTile)
    ));
}

#[tokio::test]
async fn frontier_claims_abandonment_and_their_rules() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let tile = h.claim_frontier(&a, a.center).await;

    assert_eq!(h.owner(tile).await, Some(a.id.as_uuid()));
    let view = h
        .service
        .province_view(province::province_of(tile))
        .await
        .unwrap();
    assert!(matches!(
        view.status,
        ProvinceStatus::Claimed | ProvinceStatus::Settled
    ));
    assert!(
        view.owners
            .iter()
            .any(|(owner, _)| *owner == a.id.as_uuid())
    );
    let history = h
        .service
        .chronicle_entries(Some(a.id.as_uuid()), None, None, 20)
        .await
        .unwrap();
    assert!(
        history
            .iter()
            .any(|entry| entry.kind == "territory_claimed")
    );

    assert!(matches!(
        h.service.abandon_tile(b.id, tile).await,
        Err(ConquestError::TileNotOwned)
    ));
    h.service
        .queue_build(a.id, tile, tol_model::BuildingKind::Farm)
        .await
        .unwrap();
    assert!(matches!(
        h.service.abandon_tile(a.id, tile).await,
        Err(ConquestError::TileInUse)
    ));

    let spare = {
        let others: Vec<_> = tol_core::hex::neighbors(tile).into_iter().collect();
        let mut found = None;
        for next in others {
            if h.owner(next).await.is_none()
                && tol_core::worldgen::generate_tile(&tol_config::WorldConfig::default(), next)
                    .is_some_and(|generated| generated.terrain.is_claimable())
                && h.service.claim_tile(a.id, next).await.is_ok()
            {
                found = Some(next);
                break;
            }
        }
        found.expect("a second frontier tile")
    };
    h.service.abandon_tile(a.id, spare).await.unwrap();
    assert_eq!(h.owner(spare).await, None);
    assert_eq!(
        h.count(
            "SELECT count(*) FROM territory_ownership o JOIN world_tiles t ON t.id = o.tile_id \
             WHERE t.owner_player_id IS NULL AND o.released_at IS NULL AND o.player_id = $1",
            a.id.as_uuid()
        )
        .await,
        0,
        "no open ledger row for abandoned land"
    );
    let history = h
        .service
        .chronicle_entries(Some(a.id.as_uuid()), None, None, 20)
        .await
        .unwrap();
    assert!(
        history
            .iter()
            .any(|entry| entry.kind == "territory_abandoned")
    );
}

#[tokio::test]
async fn sieges_need_war_intel_and_an_army_on_the_ground() {
    let Some(h) = harness_with(quick()).await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.add_player(h.clock.now() + TimeDelta::hours(72)).await;
    let tiles = h.claim_in_one_province(&b, a.center, 1).await;
    let center = province::province_of(tiles[0]);

    assert!(matches!(
        h.service
            .start_siege(a.id, center, SiegeKind::Province, None)
            .await,
        Err(ConquestError::NoWar)
    ));
    h.war(&a, &b).await;
    assert!(matches!(
        h.service
            .start_siege(a.id, center, SiegeKind::Province, None)
            .await,
        Err(ConquestError::NoIntel)
    ));
    assert!(matches!(
        h.service.scout_province(a.id, center).await,
        Err(ConquestError::NoArmyPresent)
    ));
    assert!(matches!(
        h.service
            .start_siege(
                a.id,
                province::province_of(tiles[0]),
                SiegeKind::Homeland,
                None
            )
            .await,
        Err(ConquestError::NothingToSiege | ConquestError::NoIntel)
    ));
    assert!(matches!(
        h.service
            .start_siege(
                a.id,
                province::province_of(c.center),
                SiegeKind::Homeland,
                None
            )
            .await,
        Err(ConquestError::NoWar)
    ));
    assert!(matches!(
        h.service
            .start_siege(
                a.id,
                tol_model::AxialCoord::new(1, 1),
                SiegeKind::Province,
                None
            )
            .await,
        Err(ConquestError::InvalidProvince)
    ));

    let first = h.arm_and_march(&a, Troops::new(0, 0, 10), tiles[0]).await;
    h.warp_to(first.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();
    let siege = h
        .service
        .start_siege(a.id, center, SiegeKind::Province, None)
        .await
        .unwrap();
    assert_eq!(siege.state(), SiegeStatus::Siege);
    assert!(matches!(
        h.service
            .start_siege(a.id, center, SiegeKind::Province, None)
            .await,
        Err(ConquestError::AlreadyUnderSiege)
    ));
    let view = h.service.province_view(center).await.unwrap();
    assert_eq!(view.status, ProvinceStatus::UnderSiege);
}

#[tokio::test]
async fn a_province_is_captured_after_occupation_with_its_buildings_and_history() {
    let Some(h) = harness_with(quick()).await else {
        return;
    };
    let a = h.open_player().await;
    // the defender must live in another province than the attacker, so the province holds only its claims
    let mut b = h.open_player().await;
    while province::province_of(b.center) == province::province_of(a.center) {
        b = h.open_player().await;
    }
    let mut tiles = h.claim_in_one_province(&b, a.center, 5).await;
    h.set_amounts(b.id, 1_000, 1_000, 1_000, 1_000).await;
    // some tiles are obstructed by props (rocks, ore): the farm goes on the first that is free, and that tile
    // becomes `tiles[0]`
    let mut built = false;
    for i in 0..tiles.len() {
        if h.service
            .queue_build(b.id, tiles[i], tol_model::BuildingKind::Farm)
            .await
            .is_ok()
        {
            tiles.swap(0, i);
            built = true;
            break;
        }
    }
    assert!(built, "some claimed tile takes a farm");
    h.clock.advance(TimeDelta::seconds(200));
    assert_eq!(
        h.service
            .economy_snapshot(b.id)
            .await
            .unwrap()
            .buildings
            .len(),
        1
    );

    let occupation = h
        .occupy_tiles(&a, &b, Troops::new(0, 0, 5), tiles.clone())
        .await;
    assert_eq!(occupation.siege.state(), SiegeStatus::Occupied);
    assert_eq!(
        h.service
            .province_view(occupation.center)
            .await
            .unwrap()
            .status,
        ProvinceStatus::Occupied
    );
    for tile in &occupation.tiles {
        assert_eq!(
            h.owner(*tile).await,
            Some(b.id.as_uuid()),
            "not yet captured"
        );
    }

    h.service
        .queue_build(
            b.id,
            // buildings need a gap, so the house goes on the homeland ring, away from the farm
            b.granted
                .iter()
                .copied()
                .find(|t| *t != b.center && tol_core::hex::distance(*t, tiles[0]) >= 3)
                .expect("a homeland tile three steps from the farm"),
            tol_model::BuildingKind::House,
        )
        .await
        .unwrap();
    let wood_before = h.amount(b.id, ResourceKind::Wood).await;
    let ends = occupation.siege.occupation_ends_at.unwrap();
    h.warp_to(ends - TimeDelta::seconds(30));
    h.warp_to(ends);
    let wood_with_house = h.amount(b.id, ResourceKind::Wood).await;
    let _ = (wood_before, wood_with_house);

    assert_eq!(h.service.complete_due_sieges().await.unwrap(), 1);

    for tile in &occupation.tiles {
        assert_eq!(h.owner(*tile).await, Some(a.id.as_uuid()), "captured");
    }
    let view = h.service.province_view(occupation.center).await.unwrap();
    assert_eq!(view.status, ProvinceStatus::Captured);
    assert_eq!(view.controller, Some(a.id.as_uuid()));
    assert_eq!(view.previous_controller, Some(b.id.as_uuid()));
    assert_eq!(view.restitution_player, Some(b.id.as_uuid()));

    let captured = h.service.economy_snapshot(a.id).await.unwrap();
    let farm = captured
        .buildings
        .iter()
        .find(|building| building.kind == tol_model::BuildingKind::Farm)
        .expect("the farm survived the change of hands");
    assert!(farm.damaged, "conquest damages but does not destroy");
    assert_eq!(farm.builder_player_id, Some(b.id));
    assert_eq!(farm.captured_from, Some(b.id));
    assert_eq!(
        farm.culture.as_deref(),
        Some("Test"),
        "culture stays with the building"
    );

    assert_eq!(
        h.count(
            "SELECT count(*) FROM territory_ownership WHERE player_id = $1 AND claim_reason = 'conquest'",
            a.id.as_uuid()
        )
        .await,
        tiles.len() as i64
    );
    assert_eq!(
        h.count(
            "SELECT count(*) FROM territory_ownership WHERE player_id = $1 AND released_at IS NOT NULL",
            b.id.as_uuid()
        )
        .await,
        tiles.len() as i64,
        "the old ledger rows are closed, not erased"
    );
    let story = h
        .service
        .chronicle_entries(
            None,
            Some((occupation.center.q, occupation.center.r)),
            None,
            20,
        )
        .await
        .unwrap();
    let entry = story
        .iter()
        .find(|entry| entry.kind == "province_captured")
        .expect("chronicle");
    assert!(entry.narrative.contains("settlements remained standing"));
    assert!(story.iter().any(|entry| entry.kind == "siege_started"));
    assert!(story.iter().any(|entry| entry.kind == "occupation_started"));

    // The defender is not erased: homeland, protection, supplies, volunteers.
    let b_view = h.service.economy_snapshot(b.id).await.unwrap();
    assert!(b_view.refuge_until.is_some());
    assert_eq!(
        h.service.homeland(b.id).await.unwrap().tiles.len(),
        b.granted.len()
    );
    assert!(
        h.service
            .list_armies(b.id)
            .await
            .unwrap()
            .iter()
            .any(|army| army.name == "Refugee Guard")
    );
    assert!(
        b_view
            .buildings
            .iter()
            .all(|building| building.kind != tol_model::BuildingKind::Farm)
    );
}

#[tokio::test]
async fn capture_is_applied_exactly_once_under_concurrency() {
    let Some(h) = harness_with(quick()).await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let occupation = h.occupy_province(&a, &b, Troops::new(0, 0, 5)).await;
    h.warp_to(occupation.siege.occupation_ends_at.unwrap());

    let mut tasks = Vec::new();
    for _ in 0..6 {
        let service = h.service.clone();
        tasks.push(tokio::spawn(
            async move { service.complete_due_sieges().await },
        ));
    }
    let mut completed = 0;
    for task in tasks {
        completed += task.await.unwrap().unwrap();
    }
    assert_eq!(completed, 1, "exactly one task completes the siege");
    assert_eq!(
        h.count(
            "SELECT count(*) FROM territory_ownership WHERE player_id = $1 AND claim_reason = 'conquest'",
            a.id.as_uuid()
        )
        .await,
        2
    );
    assert_eq!(
        h.count(
            "SELECT count(*) FROM chronicle WHERE kind = 'province_captured' AND actor_player_id = $1",
            a.id.as_uuid()
        )
        .await,
        1
    );
    assert_eq!(
        h.count(
            "SELECT count(*) FROM outbox WHERE topic = 'province_captured' AND payload->>'actor_player_id' = $1::text",
            a.id.as_uuid()
        )
        .await,
        1
    );
    assert_eq!(
        h.service.complete_due_sieges().await.unwrap(),
        0,
        "replay is a no-op"
    );
}

#[tokio::test]
async fn an_interrupted_capture_leaves_no_partial_state_and_can_be_retried() {
    let Some(h) = harness_with(quick()).await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let occupation = h.occupy_province(&a, &b, Troops::new(0, 0, 5)).await;
    h.warp_to(occupation.siege.occupation_ends_at.unwrap());

    let world = h.service.record().id;
    let name = format!("fail_{}", Uuid::new_v4().simple());
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE FUNCTION {name}() RETURNS trigger AS $$ BEGIN \
         IF NEW.kind = 'province_captured' AND NEW.world_id = '{world}' THEN \
         RAISE EXCEPTION 'injected failure'; END IF; RETURN NEW; END $$ LANGUAGE plpgsql"
    )))
    .execute(&h.pool)
    .await
    .unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE TRIGGER {name} BEFORE INSERT ON chronicle FOR EACH ROW EXECUTE FUNCTION {name}()"
    )))
    .execute(&h.pool)
    .await
    .unwrap();

    assert!(
        h.service.complete_due_sieges().await.is_err(),
        "the failure surfaces"
    );
    for tile in &occupation.tiles {
        assert_eq!(
            h.owner(*tile).await,
            Some(b.id.as_uuid()),
            "nothing half-moved"
        );
    }
    assert_eq!(
        h.count(
            "SELECT count(*) FROM territory_ownership WHERE player_id = $1 AND claim_reason = 'conquest'",
            a.id.as_uuid()
        )
        .await,
        0
    );
    let still = h.service.sieges_of(a.id).await.unwrap();
    assert_eq!(still[0].state(), SiegeStatus::Occupied);

    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DROP TRIGGER {name} ON chronicle"
    )))
    .execute(&h.pool)
    .await
    .unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!("DROP FUNCTION {name}()")))
        .execute(&h.pool)
        .await
        .unwrap();
    assert_eq!(h.service.complete_due_sieges().await.unwrap(), 1);
    for tile in &occupation.tiles {
        assert_eq!(h.owner(*tile).await, Some(a.id.as_uuid()));
    }
}

#[tokio::test]
async fn the_occupier_can_be_beaten_and_the_land_is_liberated() {
    let Some(h) = harness_with(quick()).await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let occupation = h.occupy_province(&a, &b, Troops::new(0, 0, 4)).await;
    assert_eq!(occupation.siege.state(), SiegeStatus::Occupied);

    let holder = occupation.tiles[0];
    h.set_amounts(b.id, 1_000, 1_000, 1_000, 1_000).await;
    let army = h
        .service
        .recruit_trained(b.id, None, Troops::new(0, 0, 10))
        .await
        .unwrap()
        .army;
    h.clock.advance(TimeDelta::minutes(11));
    let marching = h.service.move_army(b.id, army.id, holder).await.unwrap();
    h.warp_to(marching.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();

    let sieges = h.service.sieges_of(a.id).await.unwrap();
    assert_eq!(sieges[0].state(), SiegeStatus::Liberated);
    assert_eq!(
        h.service
            .province_view(occupation.center)
            .await
            .unwrap()
            .status,
        ProvinceStatus::Liberated
    );
    let story = h
        .service
        .chronicle_entries(
            None,
            Some((occupation.center.q, occupation.center.r)),
            None,
            20,
        )
        .await
        .unwrap();
    assert!(story.iter().any(|entry| entry.kind == "province_liberated"));

    h.clock.advance(TimeDelta::hours(30));
    assert_eq!(h.service.complete_due_sieges().await.unwrap(), 0);
    for tile in &occupation.tiles {
        assert_eq!(
            h.owner(*tile).await,
            Some(b.id.as_uuid()),
            "liberated land stays theirs"
        );
    }
}

#[tokio::test]
async fn a_homeland_can_be_occupied_but_never_taken() {
    let Some(h) = harness_with(quick()).await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let center = province::province_of(b.center);
    let inside: Vec<_> = b
        .granted
        .iter()
        .copied()
        .filter(|tile| province::province_of(*tile) == center)
        .collect();
    if inside.len() < 3 || inside.iter().any(|tile| !h.can_reach(a.center, *tile)) {
        eprintln!("homeland straddles provinces; skipping");
        return;
    }
    h.set_amounts(b.id, 1_000, 1_000, 1_000, 1_000).await;
    h.service
        .queue_build(b.id, inside[1], tol_model::BuildingKind::Farm)
        .await
        .unwrap();
    h.clock.advance(TimeDelta::seconds(200));
    let rate_before = h.service.economy_snapshot(b.id).await.unwrap().stocks[0].production_per_hour;
    assert!(rate_before > 0);

    h.war(&a, &b).await;
    let first = h.arm_and_march(&a, Troops::new(0, 0, 10), inside[0]).await;
    h.warp_to(first.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();
    let opening = h.service.battles(a.id, 1).await.unwrap().remove(0);
    assert_eq!(
        opening.plunder, [0; 4],
        "a homeland yields no plunder outside an occupation"
    );

    let siege = h
        .service
        .start_siege(a.id, center, SiegeKind::Homeland, None)
        .await
        .unwrap();
    assert_eq!(siege.kind(), SiegeKind::Homeland);
    let army = h.service.list_armies(a.id).await.unwrap().remove(0);
    for next in [inside[1], inside[2]] {
        h.clock.advance(TimeDelta::minutes(11));
        let moved = h.service.move_army(a.id, army.id, next).await.unwrap();
        h.warp_to(moved.arrives_at.unwrap());
        h.service.resolve_due_arrivals().await.unwrap();
    }
    let occupied = h.service.homeland(b.id).await.unwrap();
    let siege = occupied.occupation.expect("the homeland is occupied");
    assert_eq!(siege.state(), SiegeStatus::Occupied);

    let rate_during = h.service.economy_snapshot(b.id).await.unwrap().stocks[0].production_per_hour;
    assert!(
        rate_during < rate_before,
        "production is disrupted, not destroyed"
    );
    assert!(
        h.service
            .economy_snapshot(b.id)
            .await
            .unwrap()
            .buildings
            .len()
            == 1,
        "buildings stay"
    );

    h.warp_to(siege.occupation_ends_at.unwrap());
    assert_eq!(h.service.complete_due_sieges().await.unwrap(), 1);
    let after = h.service.homeland(b.id).await.unwrap();
    assert!(after.occupation.is_none());
    assert!(
        after.shield_until.is_some(),
        "a recovery shield follows every occupation"
    );
    assert_eq!(
        after.tiles.len(),
        b.granted.len(),
        "the homeland is still theirs"
    );
    for tile in &b.granted {
        assert_eq!(h.owner(*tile).await, Some(b.id.as_uuid()));
    }
    let rate_after = h.service.economy_snapshot(b.id).await.unwrap().stocks[0].production_per_hour;
    assert!(rate_after > rate_during, "production recovers");
    assert!(
        h.service
            .economy_snapshot(b.id)
            .await
            .unwrap()
            .refuge_until
            .is_some()
    );

    assert!(matches!(
        h.service
            .start_siege(a.id, center, SiegeKind::Homeland, None)
            .await,
        Err(ConquestError::HomelandShielded)
    ));
    h.clock.advance(TimeDelta::hours(13));
    assert!(matches!(
        h.service
            .start_siege(a.id, center, SiegeKind::Homeland, None)
            .await,
        Err(ConquestError::HomelandCooldown
            | ConquestError::TargetProtected
            | ConquestError::NoWar
            | ConquestError::NoIntel)
    ));
    let story = h
        .service
        .chronicle_entries(None, Some((center.q, center.r)), None, 30)
        .await
        .unwrap();
    assert!(story.iter().any(|entry| entry.kind == "homeland_occupied"));
    assert!(story.iter().any(|entry| entry.kind == "homeland_relieved"));
}

#[tokio::test]
async fn reconciliation_repairs_drift_and_logs_it() {
    let Some(h) = harness_with(quick()).await else {
        return;
    };
    let a = h.open_player().await;
    let tile = h.claim_frontier(&a, a.center).await;
    sqlx::query(
        "UPDATE territory_ownership SET released_at = now() WHERE released_at IS NULL \
         AND tile_id = (SELECT id FROM world_tiles WHERE world_id = $1 AND q = $2 AND r = $3)",
    )
    .bind(h.service.record().id)
    .bind(tile.q)
    .bind(tile.r)
    .execute(&h.pool)
    .await
    .unwrap();

    let report = h.service.reconcile().await.unwrap();
    assert!(
        report
            .repairs
            .iter()
            .any(|line| line.contains("ledger row restored"))
    );
    assert!(
        h.service.reconcile().await.unwrap().repairs.is_empty(),
        "stable once repaired"
    );
    let history = h
        .service
        .chronicle_entries(Some(a.id.as_uuid()), None, None, 20)
        .await
        .unwrap();
    assert!(history.iter().any(|entry| entry.kind == "reconciled"));
}

struct Collecting {
    seen: Mutex<HashSet<String>>,
    fail: Mutex<bool>,
    calls: Mutex<usize>,
}

impl OutboxSink for Collecting {
    fn deliver(&self, _topic: &str, key: &str, _payload: &Value) -> Result<(), String> {
        *self.calls.lock().unwrap() += 1;
        if *self.fail.lock().unwrap() {
            return Err("sink offline".into());
        }
        self.seen.lock().unwrap().insert(key.to_string());
        Ok(())
    }
}

#[tokio::test]
async fn the_outbox_retries_with_backoff_and_delivers_each_event_once() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let _ = h.claim_frontier(&a, a.center).await;

    let sink = Collecting {
        seen: Mutex::new(HashSet::new()),
        fail: Mutex::new(true),
        calls: Mutex::new(0),
    };
    let failed = h.service.dispatch_outbox(&sink, 500).await.unwrap();
    assert!(failed.failed > 0 && failed.delivered == 0);
    assert_eq!(
        h.service.dispatch_outbox(&sink, 500).await.unwrap().failed,
        0,
        "backoff holds retries back"
    );

    *sink.fail.lock().unwrap() = false;
    h.clock.advance(TimeDelta::hours(2));
    let ok = h.service.dispatch_outbox(&sink, 500).await.unwrap();
    assert_eq!(ok.delivered, failed.failed);
    let after = h.service.dispatch_outbox(&sink, 500).await.unwrap();
    assert_eq!(
        after.delivered + after.failed,
        0,
        "nothing is delivered twice"
    );
}

/// A route many armies take wears into a path, and the wear fades again when it is left alone.
#[tokio::test]
async fn busy_routes_wear_into_desire_paths_that_fade() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let target = b.center;
    h.war(&a, &b).await;
    // one march leaves no visible path
    h.arm_and_march(&a, Troops::new(1, 0, 0), target).await;
    assert!(h.service.traffic(a.center, 12).await.unwrap().is_empty());
    // a few more make the route show
    for _ in 0..3 {
        h.arm_and_march(&a, Troops::new(1, 0, 0), target).await;
    }
    let worn = h.service.traffic(a.center, 12).await.unwrap();
    assert!(
        !worn.is_empty(),
        "four marches over the same ground wear a path"
    );
    assert!(
        worn.iter()
            .all(|(_, _, wear)| *wear >= tol_core::traffic::FAINT)
    );
    // left alone, it fades away
    h.warp_to(h.clock.now() + TimeDelta::days(12));
    assert!(h.service.traffic(a.center, 12).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_hive_is_one_cheaper_all_or_nothing_purchase() {
    use tol_core::{hex, rules, worldgen};
    use tol_world::TerritoryError;

    let Some(h) = harness().await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let a = h.open_player().await;
    // the starting land is three rings; a hive centred on the fourth ring reaches over its edge
    let config = tol_config::WorldConfig::default();
    let centre = hex::ring(a.center, 4)
        .into_iter()
        .find(|c| {
            rules::hive_tiles(*c)
                .iter()
                .filter(|t| {
                    hex::distance(**t, a.center) >= 4
                        && worldgen::generate_tile(&config, **t)
                            .is_some_and(|g| g.terrain.is_claimable())
                })
                .count()
                >= 4
        })
        .expect("a hive with four free tiles on the fourth ring");

    // without gold nothing changes
    h.set_amounts(a.id, 0, 0, 0, 0).await;
    assert!(matches!(
        h.service.claim_hive(a.id, centre).await,
        Err(TerritoryError::InsufficientGold)
    ));
    for tile in rules::hive_tiles(centre) {
        assert!(
            hex::distance(tile, a.center) < 4 || h.owner(tile).await.is_none(),
            "a refused hive claims nothing"
        );
    }

    h.set_amounts(a.id, 0, 0, 0, 5_000).await;
    let gold_before = h.amount(a.id, ResourceKind::Gold).await;
    let outcome = h.service.claim_hive(a.id, centre).await.unwrap();
    assert!(outcome.tiles.len() >= rules::HIVE_MIN_TILES);
    // each tile costs its single price less the hive discount, and the saving is the difference
    let mut single = 0;
    let mut paid = 0;
    for tile in &outcome.tiles {
        let at = tol_model::AxialCoord::new(tile.q, tile.r);
        let d = hex::distance(at, a.center);
        let one = rules::claim_cost((d - 1).max(0));
        single += one;
        paid += rules::hive_cost(one);
        assert_eq!(h.owner(at).await, Some(a.id.as_uuid()));
    }
    assert_eq!(outcome.gold_spent, paid);
    assert_eq!(outcome.saved, single - paid);
    assert!(outcome.saved > 0);
    assert_eq!(outcome.gold_remaining, gold_before - paid);
    assert_eq!(h.amount(a.id, ResourceKind::Gold).await, gold_before - paid);
    let claimed_events = h
        .count(
            "SELECT count(*) FROM game_events WHERE player_id = $1 AND event_type = 'territory.claimed' AND (payload->>'hive')::boolean",
            a.id.as_uuid(),
        )
        .await;
    assert_eq!(claimed_events, outcome.tiles.len() as i64);

    // too far from my land: nothing in reach, so no hive
    let far = hex::from_offset(
        (hex::to_offset(a.center).0 + 40).min(250),
        hex::to_offset(a.center).1,
    );
    assert!(matches!(
        h.service.claim_hive(a.id, far).await,
        Err(TerritoryError::HiveTooSmall(_))
    ));
}
