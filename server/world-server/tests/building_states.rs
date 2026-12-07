//! Building states for the mirror/client: constructing, built, broken, burnt, fire. Live-PostgreSQL; skipped
//! without `DATABASE_URL` (see `common`).

mod common;

use chrono::TimeDelta;
use common::harness_with;
use serde_json::Value;
use sqlx::PgPool;
use tol_config::TerritoryConfig;
use tol_model::BuildingKind;
use tol_world::Clock;
use uuid::Uuid;

async fn view_state(pool: &PgPool, world: Uuid, q: i32, r: i32) -> Vec<(String, Value)> {
    sqlx::query_as::<_, (String, Value)>(
        "SELECT id, data FROM mirror_building \
         WHERE world_id = $1 AND (data ->> 'q')::int = $2 AND (data ->> 'r')::int = $3 ORDER BY id",
    )
    .bind(world)
    .bind(q)
    .bind(r)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The newest `state.building` outbox event for an entity id.
async fn last_event_state(pool: &PgPool, world: Uuid, id: &str) -> Option<String> {
    sqlx::query_scalar(
        "SELECT payload -> 'data' ->> 'state' FROM outbox \
         WHERE world_id = $1 AND topic = 'state.building' AND payload ->> 'id' = $2 \
         ORDER BY id DESC LIMIT 1",
    )
    .bind(world)
    .bind(id)
    .fetch_optional(pool)
    .await
    .unwrap()
    .flatten()
}

#[tokio::test]
async fn a_building_shows_its_state_through_construction_damage_and_battle() {
    let Some(h) = harness_with(TerritoryConfig::default()).await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let world = h.service.record().id;
    let player = h.open_player().await;
    h.set_amounts(player.id, 900, 900, 900, 900).await;
    let tile = *player
        .granted
        .iter()
        .find(|t| **t != player.center)
        .expect("a granted tile");

    // 1. queued: a constructing entity (the queue item) with start and finish times
    let queued = h
        .service
        .queue_build(player.id, tile, BuildingKind::Farm)
        .await
        .unwrap();
    let rows = view_state(&h.pool, world, tile.q, tile.r).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    let (queue_id, data) = &rows[0];
    assert_eq!(queue_id, &queued.item.id.to_string());
    assert_eq!(data["state"], "constructing");
    assert!(data["until_us"].as_i64().unwrap() > data["since_us"].as_i64().unwrap());
    assert_eq!(
        last_event_state(&h.pool, world, queue_id).await.as_deref(),
        Some("constructing"),
        "queuing a build is announced to the mirror"
    );

    // 2. completed: the queue entity is gone, a built building replaces it
    h.warp_to(h.clock.now() + TimeDelta::hours(2));
    h.service.economy_snapshot(player.id).await.unwrap();
    let rows = view_state(&h.pool, world, tile.q, tile.r).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    let (building_id, data) = rows[0].clone();
    assert_ne!(&building_id, queue_id);
    assert_eq!(data["state"], "built");
    assert_eq!(
        last_event_state(&h.pool, world, queue_id).await,
        None,
        "the finished queue item is deleted from the mirror (a delete event has no data)"
    );

    // 3. damaged and ruined
    for (condition, expected) in [
        ("damaged", "broken"),
        ("ruined", "burnt"),
        ("intact", "built"),
    ] {
        sqlx::query("UPDATE buildings SET condition = $2 WHERE id = $1::uuid")
            .bind(&building_id)
            .bind(condition)
            .execute(&h.pool)
            .await
            .unwrap();
        let rows = view_state(&h.pool, world, tile.q, tile.r).await;
        assert_eq!(rows[0].1["state"], expected);
        assert_eq!(
            last_event_state(&h.pool, world, &building_id)
                .await
                .as_deref(),
            Some(expected),
            "a condition change is announced"
        );
    }

    // 4. a battle opening on the tile sets it on fire; finishing it puts the fire out
    let battle = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO live_battles (id, world_id, attacker_player_id, defender_player_id, attacker_army_id, ctx, started_at) \
         VALUES ($1, $2, $3, $3, $4, $5, now())",
    )
    .bind(battle)
    .bind(world)
    .bind(player.id.as_uuid())
    .bind(Uuid::now_v7())
    .bind(serde_json::json!({"dest": {"q": tile.q, "r": tile.r}}))
    .execute(&h.pool)
    .await
    .unwrap();
    assert_eq!(
        view_state(&h.pool, world, tile.q, tile.r).await[0].1["state"],
        "fire"
    );
    assert_eq!(
        last_event_state(&h.pool, world, &building_id)
            .await
            .as_deref(),
        Some("fire"),
        "a battle starting is announced for the buildings on its tile"
    );
    sqlx::query("UPDATE live_battles SET status = 'finished', finished_at = now() WHERE id = $1")
        .bind(battle)
        .execute(&h.pool)
        .await
        .unwrap();
    assert_eq!(
        view_state(&h.pool, world, tile.q, tile.r).await[0].1["state"],
        "built"
    );
    assert_eq!(
        last_event_state(&h.pool, world, &building_id)
            .await
            .as_deref(),
        Some("built"),
        "the fire going out is announced"
    );
}
