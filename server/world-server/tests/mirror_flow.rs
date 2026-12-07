//! Real SpacetimeDB integration: delivery, idempotency, invalid payloads,
//! out-of-order events, network failures, timeouts, restarts, downtime
//! recovery, and reconciliation. Skipped unless a throwaway mirror database is
//! configured:
//!
//!   SPACETIMEDB_RESET=1 SPACETIMEDB_DATABASE=tol-mirror-test scripts/spacetime-deploy.sh
//!   SPACETIMEDB_TEST_URL=http://127.0.0.1:3000 SPACETIMEDB_TEST_DB=tol-mirror-test \
//!   SPACETIMEDB_TEST_TOKEN=$(cat .spacetime/owner.token) \
//!   SPACETIMEDB_TEST_CONTAINER=the-open-lands-spacetimedb-1 DATABASE_URL=... \
//!   cargo test -p tol-world --test mirror_flow -- --nocapture

mod common;
use common::RecruitTrained;

use std::{
    net::TcpListener,
    process::Command,
    time::{Duration, Instant},
};

use chrono::TimeDelta;
use common::{Harness, harness};
use serde_json::{Value, json};
use tol_model::BuildingKind;
use tol_world::{
    HttpTransport, Mirror, MirrorReport, OutboxSink, SpacetimeConfig, SpacetimeSink, Transport,
};
use uuid::Uuid;

struct Env {
    config: SpacetimeConfig,
    container: String,
}

fn env() -> Option<Env> {
    let db = std::env::var("SPACETIMEDB_TEST_DB").ok()?;
    assert!(
        db.contains("test"),
        "refusing to use a non-test mirror database"
    );
    Some(Env {
        config: SpacetimeConfig {
            base_url: std::env::var("SPACETIMEDB_TEST_URL").ok()?,
            database: db,
            token: std::env::var("SPACETIMEDB_TEST_TOKEN").ok(),
        },
        container: std::env::var("SPACETIMEDB_TEST_CONTAINER").ok()?,
    })
}

fn mirror(env: &Env) -> Mirror<HttpTransport> {
    Mirror::new(
        env.config.clone(),
        HttpTransport::new(Duration::from_secs(5)),
    )
}

fn sink(env: &Env, timeout: Duration) -> SpacetimeSink<HttpTransport> {
    SpacetimeSink::new(env.config.clone(), HttpTransport::new(timeout))
}

fn docker(args: &[&str], container: &str) {
    let status = Command::new("docker")
        .args(args)
        .arg(container)
        .status()
        .unwrap();
    assert!(status.success(), "docker {args:?} failed");
}

fn wait_for_server(env: &Env) {
    let started = Instant::now();
    loop {
        if mirror(env).query("SELECT * FROM sync_state").is_ok() {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "server did not come back"
        );
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn counters(env: &Env) -> (i64, i64, i64) {
    let rows = mirror(env)
        .query("SELECT applied, stale, duplicates FROM sync_state")
        .unwrap();
    let r = &rows[0];
    (
        r[0].as_i64().unwrap(),
        r[1].as_i64().unwrap(),
        r[2].as_i64().unwrap(),
    )
}

fn scalar(env: &Env, sql: &str) -> i64 {
    mirror(env).query(sql).unwrap()[0][0].as_i64().unwrap()
}

async fn pending(h: &Harness) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM outbox WHERE world_id = $1 AND delivered_at IS NULL")
        .bind(h.service.record().id)
        .fetch_one(&h.pool)
        .await
        .unwrap()
}

async fn retry_now(h: &Harness) {
    sqlx::query(
        "UPDATE outbox SET next_attempt_at = now() WHERE world_id = $1 AND delivered_at IS NULL",
    )
    .bind(h.service.record().id)
    .execute(&h.pool)
    .await
    .unwrap();
}

async fn drain(h: &Harness, sink: &dyn OutboxSink) -> (usize, usize) {
    let (mut ok, mut bad) = (0, 0);
    loop {
        let report = h.service.dispatch_outbox(sink, 200).await.unwrap();
        ok += report.delivered;
        bad += report.failed;
        if report.delivered + report.failed == 0 || report.delivered == 0 {
            return (ok, bad);
        }
    }
}

/// What the scheduler does over several ticks: retry until the queue drains or
/// the server has had a fair chance to finish starting.
async fn drain_with_retries(h: &Harness, sink: &dyn OutboxSink, goal: usize) -> usize {
    let mut delivered = 0;
    for _ in 0..20 {
        retry_now(h).await;
        delivered += drain(h, sink).await.0;
        if delivered >= goal {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    delivered
}

fn db_micros_sql() -> &'static str {
    "SELECT floor(extract(epoch FROM clock_timestamp()) * 1000000)::bigint"
}

#[tokio::test]
async fn the_mirror_follows_postgres_and_recovers_from_every_failure() {
    let (Some(env), Some(h)) = (env(), harness().await) else {
        eprintln!("mirror env or DATABASE_URL not set; skipping");
        return;
    };
    let live = sink(&env, Duration::from_secs(5));

    // ---- 1. real delivery of game activity -------------------------------
    let a = h.open_player().await;
    let b = h.open_player().await;
    h.set_amounts(a.id, 1_000, 1_000, 1_000, 1_000).await;
    let tile = a.granted.iter().copied().find(|t| *t != a.center).unwrap();
    h.service
        .queue_build(a.id, tile, BuildingKind::Farm)
        .await
        .unwrap();
    h.clock.advance(TimeDelta::seconds(200));
    h.service.economy_snapshot(a.id).await.unwrap();
    let kingdom = h
        .service
        .create_kingdom(a.id, "Mirror Realm")
        .await
        .unwrap()
        .id;
    let recruit = h
        .service
        .recruit_trained(a.id, Some("Watch".into()), tol_model::Troops::new(3, 0, 0))
        .await
        .unwrap();

    let queued = pending(&h).await;
    assert!(queued > 10, "game activity produced {queued} outbox events");
    let before = counters(&env);
    live.deliver("mystery", "probe", &json!({}))
        .expect_err("unknown types are rejected");
    let (delivered, failed) = drain(&h, &live).await;
    assert_eq!(
        (delivered as i64, failed),
        (queued, 0),
        "every event acknowledged by the server"
    );
    assert_eq!(pending(&h).await, 0);
    let after = counters(&env);
    assert_eq!(
        after.0 - before.0,
        queued,
        "the mirror applied exactly what was delivered"
    );
    let me = a.id.as_uuid().to_string();
    assert_eq!(
        scalar(
            &env,
            &format!("SELECT COUNT(*) AS n FROM player WHERE player_id = '{me}'")
        ),
        1
    );
    assert_eq!(
        scalar(
            &env,
            &format!("SELECT COUNT(*) AS n FROM kingdom WHERE kingdom_id = '{kingdom}'")
        ),
        1
    );
    assert!(
        scalar(
            &env,
            &format!("SELECT COUNT(*) AS n FROM tile_owner WHERE owner = '{me}'")
        ) >= 7
    );
    let army = recruit.army.id;
    assert_eq!(
        scalar(
            &env,
            &format!(
                "SELECT COUNT(*) AS n FROM tile_owner WHERE tile = {}",
                ((a.center.q as i64) << 32) | i64::from(a.center.r as u32)
            )
        ),
        1
    );
    // Private tables are not readable by an anonymous client.
    let anon = Mirror::new(
        SpacetimeConfig {
            token: None,
            ..env.config.clone()
        },
        HttpTransport::new(Duration::from_secs(5)),
    );
    assert!(
        anon.query("SELECT * FROM army").is_err(),
        "armies are private"
    );
    assert!(
        anon.query("SELECT * FROM tile_owner").is_ok(),
        "ownership is public"
    );
    let _ = army;

    // ---- 2. idempotency: the ack was lost, so everything is delivered again
    sqlx::query(
        "UPDATE outbox SET delivered_at = NULL, next_attempt_at = now() WHERE world_id = $1",
    )
    .bind(h.service.record().id)
    .execute(&h.pool)
    .await
    .unwrap();
    let rows_before = scalar(&env, "SELECT COUNT(*) AS n FROM tile_owner");
    let (redelivered, failed) = drain(&h, &live).await;
    assert_eq!(failed, 0);
    let again = counters(&env);
    assert_eq!(redelivered as i64, queued);
    assert_eq!(again.0, after.0, "nothing is applied twice");
    assert_eq!(
        again.2 - after.2,
        queued,
        "every repeat is recognised as a duplicate"
    );
    assert_eq!(
        scalar(&env, "SELECT COUNT(*) AS n FROM tile_owner"),
        rows_before
    );

    // ---- 3. invalid payloads and partial processing -----------------------
    let world = h.service.record().id;
    let good = Uuid::new_v4();
    for (topic, key, payload) in [
        (
            "state.player",
            format!("bad-1-{good}"),
            json!({"entity": "player", "op": "upsert", "id": "not-a-uuid", "version": 5, "data": {"display_name": "x", "civilization": "y"}}),
        ),
        ("mystery", format!("bad-2-{good}"), json!({})),
        (
            "state.player",
            format!("good-{good}"),
            json!({"entity": "player", "op": "upsert", "id": good.to_string(), "version": 7, "data": {"display_name": "Extra", "civilization": "Test"}}),
        ),
        (
            "state.army",
            format!("bad-3-{good}"),
            json!({"entity": "army", "op": "upsert", "id": good.to_string(), "version": 9, "data": {"owner": good.to_string(), "q": 1, "r": 1, "status": "teleporting", "spearmen": 1, "archers": 0, "cavalry": 0}}),
        ),
    ] {
        sqlx::query("INSERT INTO outbox (world_id, topic, idempotency_key, payload, next_attempt_at) VALUES ($1, $2, $3, $4, now())")
            .bind(world).bind(topic).bind(&key).bind(&payload).execute(&h.pool).await.unwrap();
    }
    let (ok, bad) = drain(&h, &live).await;
    assert_eq!(
        (ok, bad),
        (1, 3),
        "the valid event is not blocked by invalid neighbours"
    );
    let still: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox WHERE world_id = $1 AND delivered_at IS NULL AND attempts >= 1")
        .bind(world).fetch_one(&h.pool).await.unwrap();
    assert_eq!(still, 3, "rejected events stay queued, never acknowledged");
    assert_eq!(
        scalar(
            &env,
            &format!("SELECT COUNT(*) AS n FROM player WHERE player_id = '{good}'")
        ),
        1
    );

    // ---- 4. out-of-order events never overwrite newer state ---------------
    let oo = Uuid::new_v4().to_string();
    let event = |version: i64, name: &str| json!({"entity": "player", "op": "upsert", "id": oo, "version": version, "data": {"display_name": name, "civilization": "Test"}});
    let m = mirror(&env);
    m.deliver(
        "state.player",
        &format!("oo-new-{oo}"),
        &event(2_000, "Newest"),
    )
    .unwrap();
    m.deliver(
        "state.player",
        &format!("oo-old-{oo}"),
        &event(1_000, "Older"),
    )
    .unwrap();
    let name = &m
        .query(&format!(
            "SELECT display_name FROM player WHERE player_id = '{oo}'"
        ))
        .unwrap()[0][0];
    assert_eq!(name, "Newest");
    let outcome = &m
        .query(&format!(
            "SELECT outcome FROM applied_event WHERE key = 'oo-old-{oo}'"
        ))
        .unwrap()[0][0];
    assert_eq!(
        outcome, "stale",
        "the late event is acknowledged but ignored"
    );
    m.deliver(
        "state.player",
        &format!("oo-del-{oo}"),
        &json!({"entity": "player", "op": "delete", "id": oo, "version": 3_000, "data": null}),
    )
    .unwrap();
    m.deliver(
        "state.player",
        &format!("oo-late-{oo}"),
        &event(2_500, "Zombie"),
    )
    .unwrap();
    assert_eq!(
        scalar(
            &env,
            &format!("SELECT COUNT(*) AS n FROM player WHERE player_id = '{oo}'")
        ),
        0,
        "a tombstone beats a late upsert"
    );

    // ---- 5. network failure and timeout ----------------------------------
    h.service.economy_snapshot(a.id).await.unwrap();
    h.clock.advance(TimeDelta::seconds(5));
    h.service
        .recruit_trained(a.id, None, tol_model::Troops::new(1, 0, 0))
        .await
        .unwrap();
    let queued = pending(&h).await;
    assert!(queued > 3);
    retry_now(&h).await;
    let dead = SpacetimeConfig {
        base_url: "http://127.0.0.1:9".into(),
        ..env.config.clone()
    };
    let refused = SpacetimeSink::new(dead, HttpTransport::new(Duration::from_secs(2)));
    let (ok, bad) = drain(&h, &refused).await;
    assert_eq!(ok, 0);
    assert!(bad as i64 >= queued, "connection refused fails every event");

    let hole = TcpListener::bind("127.0.0.1:0").unwrap(); // accepts, never answers
    let slow = SpacetimeConfig {
        base_url: format!("http://{}", hole.local_addr().unwrap()),
        ..env.config.clone()
    };
    let hung = SpacetimeSink::new(slow, HttpTransport::new(Duration::from_millis(400)));
    retry_now(&h).await;
    let started = Instant::now();
    let report = h.service.dispatch_outbox(&hung, 1).await.unwrap();
    assert_eq!((report.delivered, report.failed), (0, 1));
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "a hung server times out instead of blocking"
    );
    assert!(
        pending(&h).await >= queued,
        "nothing acknowledged without a confirmed response"
    );
    drop(hole);

    // ---- 6. server restart ------------------------------------------------
    let applied_before_restart = counters(&env).0;
    docker(&["restart"], &env.container);
    retry_now(&h).await;
    // May fail while the server boots or may already succeed; both are fine.
    let early = h
        .service
        .dispatch_outbox(&live, 50)
        .await
        .unwrap()
        .delivered;
    wait_for_server(&env);
    assert!(
        counters(&env).0 >= applied_before_restart,
        "state survived the restart"
    );
    let ok = early + drain_with_retries(&h, &live, 1).await;
    assert!(ok > 0, "delivery resumes after the restart");
    // The 3 invalid events from step 3 are still (correctly) rejected.
    assert_eq!(pending(&h).await, 3);

    // ---- 7. downtime recovery --------------------------------------------
    docker(&["stop"], &env.container);
    h.clock.advance(TimeDelta::seconds(5));
    h.service
        .recruit_trained(a.id, None, tol_model::Troops::new(2, 0, 0))
        .await
        .unwrap();
    h.service
        .queue_build(a.id, a.granted[2], BuildingKind::Farm)
        .await
        .ok();
    let queued_down = pending(&h).await - 3;
    assert!(queued_down >= 1);
    retry_now(&h).await;
    let down = HttpTransport::new(Duration::from_secs(1));
    let sink_down = SpacetimeSink::new(env.config.clone(), down);
    let (ok, bad) = drain(&h, &sink_down).await;
    assert_eq!(ok, 0);
    assert!(bad >= 1, "events fail while the server is down");
    docker(&["start"], &env.container);
    wait_for_server(&env);
    let ok = drain_with_retries(&h, &live, queued_down as usize).await;
    assert!(
        ok as i64 >= queued_down,
        "everything queued during the outage is delivered"
    );

    // ---- 8. reconciliation ------------------------------------------------
    // Settle the invalid fixtures so they do not mask real findings.
    sqlx::query("DELETE FROM outbox WHERE world_id = $1 AND delivered_at IS NULL")
        .bind(world)
        .execute(&h.pool)
        .await
        .unwrap();
    h.service.economy_snapshot(a.id).await.unwrap();
    h.service.economy_snapshot(b.id).await.unwrap();
    // The two fixture players that exist only in the mirror are "extra".
    let clean_up = h.service.reconcile_mirror(&m, true).await.unwrap();
    let extras = clean_up.of_kind("extra_in_mirror");
    assert!(
        extras
            .iter()
            .any(|d| d.id.as_deref() == Some(&good.to_string())),
        "the fixture player is found as extra"
    );
    let second = h.service.reconcile_mirror(&m, false).await.unwrap();
    assert!(
        second.discrepancies.is_empty(),
        "after repair the databases agree: {:?}",
        second.discrepancies
    );
    assert!(
        second.rows_postgres["resource"] > 0 && second.rows_mirror["resource"] > 0,
        "resources were mirrored by the snapshot"
    );

    let building: String =
        sqlx::query_scalar("SELECT id::text FROM buildings WHERE world_id = $1 LIMIT 1")
            .bind(world)
            .fetch_one(&h.pool)
            .await
            .unwrap();
    let now_us: i64 = sqlx::query_scalar(db_micros_sql())
        .fetch_one(&h.pool)
        .await
        .unwrap();
    // (a) the mirror lost a row, (b) holds conflicting content, (c) holds a stray row,
    // (d) holds *newer* content, (e) never applied an event PostgreSQL thinks was delivered.
    let uuid2 = Uuid::new_v4().to_string();
    let army_id: String =
        sqlx::query_scalar("SELECT id::text FROM armies WHERE world_id = $1 LIMIT 1")
            .bind(world)
            .fetch_one(&h.pool)
            .await
            .unwrap();
    m.deliver("state.building", &format!("x-del-{uuid2}"), &json!({"entity": "building", "op": "delete", "id": building, "version": now_us, "data": null})).unwrap();
    m.deliver("state.army", &format!("x-bad-{uuid2}"), &json!({"entity": "army", "op": "upsert", "id": army_id, "version": now_us + 1, "data": {"owner": a.id.as_uuid().to_string(), "q": 99, "r": 99, "status": "idle", "dest_q": null, "dest_r": null, "spearmen": 1, "archers": 1, "cavalry": 1}})).unwrap();
    m.deliver("state.building", &format!("x-stray-{uuid2}"), &json!({"entity": "building", "op": "upsert", "id": uuid2, "version": now_us, "data": {"owner": a.id.as_uuid().to_string(), "q": 5, "r": 5, "kind": 1, "level": 1}})).unwrap();
    let future = now_us + 3_600_000_000;
    let other: String = sqlx::query_scalar(
        "SELECT id::text FROM buildings WHERE world_id = $1 AND id::text <> $2 LIMIT 1",
    )
    .bind(world)
    .bind(&building)
    .fetch_optional(&h.pool)
    .await
    .unwrap()
    .unwrap_or_else(|| building.clone());
    let _ = (other, future);
    let lost = format!("lost-{uuid2}");
    sqlx::query("INSERT INTO outbox (world_id, topic, idempotency_key, payload, delivered_at, next_attempt_at) VALUES ($1, 'state.player', $2, $3, now(), now())")
        .bind(world).bind(&lost)
        .bind(json!({"entity": "player", "op": "upsert", "id": a.id.as_uuid().to_string(), "version": 1, "data": {"display_name": "irrelevant", "civilization": "x"}}))
        .execute(&h.pool).await.unwrap();

    let found: MirrorReport = h.service.reconcile_mirror(&m, false).await.unwrap();
    let kinds = |k: &str| found.of_kind(k).len();
    assert_eq!(kinds("missing_in_mirror"), 1, "{:?}", found.discrepancies);
    assert_eq!(kinds("digest_mismatch"), 1);
    assert_eq!(kinds("extra_in_mirror"), 1);
    assert_eq!(kinds("undelivered_event"), 1);
    assert_eq!(found.repaired, 0, "a detect-only run changes nothing");

    let fixed = h.service.reconcile_mirror(&m, true).await.unwrap();
    assert_eq!(fixed.repair_failed, 0);
    assert!(fixed.repaired >= 4);
    let clean = h.service.reconcile_mirror(&m, false).await.unwrap();
    assert!(
        clean.discrepancies.is_empty(),
        "converged: {:?}",
        clean.discrepancies
    );

    // Newer mirror state is reported but never overwritten.
    m.deliver("state.army", &format!("x-future-{uuid2}"), &json!({"entity": "army", "op": "upsert", "id": army_id, "version": future, "data": {"owner": a.id.as_uuid().to_string(), "q": 7, "r": 7, "status": "idle", "dest_q": null, "dest_r": null, "spearmen": 9, "archers": 9, "cavalry": 9}})).unwrap();
    let guarded = h.service.reconcile_mirror(&m, true).await.unwrap();
    assert_eq!(
        guarded.of_kind("mirror_newer").len(),
        1,
        "{:?}",
        guarded.discrepancies
    );
    assert_eq!(
        scalar(
            &env,
            &format!("SELECT spearmen FROM army WHERE army_id = '{army_id}'")
        ),
        9,
        "newer mirror state was not overwritten"
    );

    // Audit trail and checkpoints exist.
    let audited: i64 = sqlx::query_scalar("SELECT count(*) FROM sync_audit WHERE world_id = $1 AND kind IN ('missing_in_mirror','digest_mismatch','extra_in_mirror','undelivered_event','repaired','mirror_newer','run_summary')")
        .bind(world).fetch_one(&h.pool).await.unwrap();
    assert!(audited >= 10, "audit rows: {audited}");
    let checkpoints: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sync_checkpoint WHERE world_id = $1")
            .bind(world)
            .fetch_one(&h.pool)
            .await
            .unwrap();
    assert_eq!(checkpoints, 12, "11 entities plus the outbox position");
    let verified: i64 = sqlx::query_scalar(
        "SELECT last_outbox_id FROM sync_checkpoint WHERE world_id = $1 AND entity = '_outbox'",
    )
    .bind(world)
    .fetch_one(&h.pool)
    .await
    .unwrap();
    assert!(verified > 0, "the outbox checkpoint advanced");

    // A stuck event is reported rather than retried forever in silence.
    sqlx::query("INSERT INTO outbox (world_id, topic, idempotency_key, payload, attempts, next_attempt_at) VALUES ($1, 'mystery', $2, '{}', 9, now() + interval '1 day')")
        .bind(world)
        .bind(format!("stuck-{}", Uuid::new_v4())).execute(&h.pool).await.unwrap();
    let report = h.service.reconcile_mirror(&m, false).await.unwrap();
    assert_eq!(report.of_kind("stuck_event").len(), 1);
    let _ = (
        Value::Null,
        Transport::sql as fn(&HttpTransport, &str, Option<&str>, &str) -> Result<Value, String>,
    );
}
