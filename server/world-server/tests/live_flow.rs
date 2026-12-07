//! Live PostgreSQL verification of human-commanded real-time battles.
//! The simulation is stepped by hand here; skipped unless `DATABASE_URL` is set.

mod common;
use common::RecruitTrained;

use common::harness;
use tol_core::realtime::{self, Action, Order, Side};
use tol_model::{ArmyStatus, Troops, UnitKind};
use tol_world::{MilitaryError, WorldService};

async fn finish(service: &WorldService, id: uuid::Uuid) {
    for _ in 0..80 {
        if service.advance_live(id, 50).await.unwrap() {
            return;
        }
    }
    panic!("the battle never ended");
}

#[tokio::test]
async fn a_watched_clash_is_held_open_commanded_by_humans_and_replayable() {
    let Some(h) = harness().await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;
    h.set_amounts(b.id, 1_000, 1_000, 1_000, 1_000).await;
    h.service
        .recruit_trained(b.id, Some("Guard".into()), Troops::new(8, 0, 0))
        .await
        .unwrap();
    h.war(&a, &b).await;

    let _watching = h.service.presence(b.id);
    let march = h.arm_and_march(&a, Troops::new(0, 0, 6), b.center).await;
    h.warp_to(march.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();

    let view = h
        .service
        .live_battle_of(b.id)
        .expect("the clash opens at once");
    assert_eq!(view.side, Side::Defender);
    let attacker_view = h.service.live_battle_of(a.id).unwrap();
    assert_eq!(attacker_view.side, Side::Attacker);
    assert_eq!(attacker_view.battle_id, view.battle_id);
    assert!(
        h.service.battles(a.id, 5).await.unwrap().is_empty(),
        "not decided yet"
    );
    let frozen = h.service.list_armies(a.id).await.unwrap();
    assert_eq!(frozen[0].status, ArmyStatus::Fighting);
    assert!(
        h.service
            .list_armies(b.id)
            .await
            .unwrap()
            .iter()
            .all(|army| army.status == ArmyStatus::Fighting),
        "both sides are frozen while the fight runs"
    );

    let id = view.battle_id;
    let mut feed = h
        .service
        .subscribe_live(id)
        .expect("snapshots are streamed");
    let retreat = Action::Order {
        order: Order::Retreat,
    };
    assert!(
        matches!(
            h.service
                .submit_live_command(c.id, id, UnitKind::Cavalry, retreat),
            Err(MilitaryError::NoLiveBattle)
        ),
        "outsiders cannot command"
    );
    for _ in 0..9 {
        h.service
            .submit_live_command(
                a.id,
                id,
                UnitKind::Cavalry,
                Action::Order { order: Order::Hold },
            )
            .unwrap();
    }
    h.service
        .submit_live_command(a.id, id, UnitKind::Cavalry, retreat)
        .unwrap();
    assert!(matches!(
        h.service
            .submit_live_command(a.id, id, UnitKind::Cavalry, retreat),
        Err(MilitaryError::OrderRateLimited)
    ));

    h.service.advance_live(id, 4).await.unwrap();
    let snapshot = feed.recv().await.unwrap();
    assert!(snapshot.tick > 0);
    assert!(snapshot.squads.iter().any(|s| s.side == Side::Attacker));
    finish(&h.service, id).await;

    assert!(h.service.live_battle_of(a.id).is_none());
    let report = h.service.battles(a.id, 5).await.unwrap().remove(0);
    assert_eq!(report.mode, "live");
    assert!(report.ticks > 0);
    assert!(!report.attacker_wins);
    assert!(
        report
            .attacker_troops
            .minus(&report.attacker_losses)
            .total()
            > 0,
        "a timely human retreat saved part of the army"
    );
    let logged: Vec<(i64, realtime::Command)> =
        serde_json::from_value(report.commands.clone()).unwrap();
    assert!(!logged.is_empty());
    assert!(
        logged
            .iter()
            .all(|(_, command)| command.side == Side::Attacker),
        "only the attacker commanded"
    );

    let mut replay = realtime::Battle::new(
        &h.military,
        realtime::SimInput {
            seed: report.seed.cast_unsigned(),
            attacker: report.attacker_troops,
            defender: report.defender_troops,
            militia: report.militia,
            terrain_defense_percent: report.terrain_defense_percent,
            fortification_percent: report.fortification_percent,
            variance_percent: report.variance_percent,
        },
    );
    replay.run(&logged);
    let again = replay.outcome().unwrap();
    assert_eq!(
        report.attacker_troops.minus(&report.attacker_losses),
        again.attacker_survivors
    );
    assert_eq!(
        again.ticks, report.ticks,
        "the log replays the fight exactly"
    );

    let armies = h.service.list_armies(a.id).await.unwrap();
    assert!(armies.iter().all(|army| army.status == ArmyStatus::Idle));
    assert!(
        h.service
            .list_armies(b.id)
            .await
            .unwrap()
            .iter()
            .all(|army| army.status == ArmyStatus::Idle)
    );
    assert!(!h.service.advance_live(id, 1).await.is_err());
    assert_eq!(
        h.service.battles(a.id, 5).await.unwrap().len(),
        1,
        "applied exactly once"
    );
}

#[tokio::test]
async fn a_crash_mid_battle_is_recovered_from_the_stored_command_log() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    h.war(&a, &b).await;

    let _watching = h.service.presence(a.id);
    let march = h.arm_and_march(&a, Troops::new(0, 0, 6), b.center).await;
    h.warp_to(march.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();
    let id = h.service.live_battle_of(a.id).expect("live").battle_id;

    h.service
        .submit_live_command(
            a.id,
            id,
            UnitKind::Cavalry,
            Action::Order { order: Order::Hold },
        )
        .unwrap();
    h.service.advance_live(id, 30).await.unwrap();
    assert_eq!(
        h.count(
            "SELECT jsonb_array_length(commands)::bigint FROM live_battles WHERE attacker_player_id = $1",
            a.id.as_uuid()
        )
        .await,
        1,
        "orders are persisted as they are accepted"
    );

    // The server dies: a fresh process finishes the fight from the database alone.
    let restarted = WorldService::new(
        h.pool.clone(),
        h.service.record().clone(),
        h.service.economy().clone(),
    )
    .with_clock(h.clock.clone())
    .with_manual_live();
    assert_eq!(restarted.recover_live_battles().await.unwrap(), 1);
    assert_eq!(
        restarted.recover_live_battles().await.unwrap(),
        0,
        "recovery is idempotent"
    );

    let report = restarted.battles(a.id, 5).await.unwrap().remove(0);
    assert_eq!(report.mode, "live");
    assert_eq!(restarted.battles(b.id, 5).await.unwrap().len(), 1);
    let armies = restarted.list_armies(a.id).await.unwrap();
    assert!(
        armies
            .iter()
            .all(|army| army.status != ArmyStatus::Fighting)
    );
}
