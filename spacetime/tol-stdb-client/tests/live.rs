//! Real-server client subscription test. Skipped unless a throwaway mirror
//! database is configured:
//!
//!   STDB_URL=http://127.0.0.1:3000 STDB_DB=tol-mirror-test STDB_OWNER_TOKEN=$(cat ../../.spacetime/owner.token) \
//!   STDB_LINK_SECRET=dev-only-link-secret-0123456789abcdef0123 cargo test -- --nocapture

use std::{
    sync::{Arc, Mutex, atomic::Ordering},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use spacetimedb_sdk::{DbContext, Table};
use tol_stdb_client::{LinkToken, Session, module_bindings::*, sign_link};

struct Env {
    url: String,
    db: String,
    owner: String,
    secret: String,
}

fn env() -> Option<Env> {
    let db = std::env::var("STDB_DB").ok()?;
    assert!(
        db.contains("test"),
        "refusing to use a non-test mirror database"
    );
    Some(Env {
        url: std::env::var("STDB_URL").ok()?,
        db,
        owner: std::env::var("STDB_OWNER_TOKEN").ok()?,
        secret: std::env::var("STDB_LINK_SECRET").ok()?,
    })
}

/// Deliver one event the way the scheduler's sink does.
fn deliver(env: &Env, topic: &str, key: &str, payload: Value) -> Result<(), String> {
    let url = format!("{}/v1/database/{}/call/apply_outbox_event", env.url, env.db);
    let mut response = ureq::post(&url)
        .config()
        .http_status_as_error(false)
        .build()
        .header("Authorization", &format!("Bearer {}", env.owner))
        .header("Content-Type", "application/json")
        .send(json!([topic, key, payload.to_string()]).to_string())
        .map_err(|e| e.to_string())?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(response.body_mut().read_to_string().unwrap_or_default())
    }
}

fn state(env: &Env, entity: &str, id: &str, version: i64, data: Value) {
    let key = format!("t:{entity}:{id}:{version}:{}", rand_suffix());
    deliver(
        env,
        &format!("state.{entity}"),
        &key,
        json!({"entity": entity, "op": "upsert", "id": id, "version": version, "data": data}),
    )
    .unwrap_or_else(|e| panic!("{entity} {id}: {e}"));
}

fn rand_suffix() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    format!(
        "{:x}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

fn wait(what: &str, mut ok: impl FnMut() -> bool) {
    let started = Instant::now();
    while !ok() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn uuid(n: u8) -> String {
    format!("00000000-0000-4000-8000-0000000000{n:02x}")
}

fn tile_key(q: i32, r: i32) -> i64 {
    (i64::from(q) << 32) | i64::from(r as u32)
}

fn connect(env: &Env, player: &str, token: Option<String>) -> Session {
    let session = Session::connect(&env.url, &env.db, token).expect("connects");
    let expires = 4_000_000_000;
    session
        .link(&LinkToken {
            player_id: player.to_string(),
            expires_unix: expires,
            mac: sign_link(&env.secret, player, expires),
        })
        .expect("link call is sent");
    session.subscribe();
    wait("initial sync", || session.synced.load(Ordering::SeqCst));
    session
}

#[test]
fn clients_subscribe_see_live_updates_and_only_what_they_may() {
    let Some(env) = env() else {
        eprintln!("STDB_* not set; skipping");
        return;
    };
    let (ann, bob) = (uuid(1), uuid(2));
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_micros() as i64
    };
    // World before anyone connects: initial state must be delivered on subscribe.
    for (q, r) in [(0, 0), (1, 0), (0, 1)] {
        state(
            &env,
            "tile",
            &format!("{q},{r}"),
            now(),
            json!({"q": q, "r": r, "owner": ann, "kingdom": null, "tile_class": "homeland"}),
        );
    }
    let ann_building = uuid(10);
    state(
        &env,
        "building",
        &ann_building,
        now(),
        json!({"owner": ann, "q": 0, "r": 0, "kind": 1, "level": 1}),
    );
    state(
        &env,
        "army",
        &uuid(11),
        now(),
        json!({"owner": ann, "q": 0, "r": 0, "status": "idle", "dest_q": null, "dest_r": null, "spearmen": 5, "archers": 0, "cavalry": 0}),
    );

    // ---- authentication ---------------------------------------------------
    let stranger = Session::connect(&env.url, &env.db, None).expect("anonymous connection works");
    stranger.subscribe();
    wait("anonymous sync", || stranger.synced.load(Ordering::SeqCst));
    assert_eq!(
        stranger.tile_count(),
        3,
        "public ownership is visible without linking"
    );
    assert_eq!(
        stranger.conn.db.my_buildings().count(),
        0,
        "but private state is not"
    );
    // A forged link is refused; the identity stays unlinked.
    let refused = Arc::new(Mutex::new(None::<String>));
    {
        let refused = refused.clone();
        stranger
            .conn
            .reducers
            .link_identity_then(
                ann.clone(),
                4_000_000_000,
                "00".repeat(32),
                move |_, result| {
                    *refused.lock().unwrap() = Some(format!("{result:?}"));
                },
            )
            .unwrap();
    }
    wait("link rejection", || refused.lock().unwrap().is_some());
    assert!(
        refused
            .lock()
            .unwrap()
            .as_deref()
            .unwrap()
            .contains("rejected"),
        "{:?}",
        refused.lock().unwrap()
    );
    assert_eq!(stranger.conn.db.my_buildings().count(), 0);

    // ---- initial sync and private visibility -------------------------------
    let a = connect(&env, &ann, None);
    let b = connect(&env, &bob, None);
    assert_eq!(a.tile_count(), 3);
    wait("ann sees her building", || {
        a.conn.db.my_buildings().count() == 1
    });
    wait("ann sees her army", || a.conn.db.my_armies().count() == 1);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        b.conn.db.my_buildings().count(),
        0,
        "bob cannot see ann's buildings"
    );
    assert_eq!(b.conn.db.shared_buildings().count(), 0);
    assert_eq!(b.conn.db.shared_armies().count(), 0);

    // ---- live territory + building updates, with latency ------------------
    let seen = Arc::new(Mutex::new(Vec::<(i32, Instant)>::new()));
    {
        let seen = seen.clone();
        b.conn
            .db
            .tile_owner()
            .on_insert(move |_, row| seen.lock().unwrap().push((row.q, Instant::now())));
    }
    let mut latencies = Vec::new();
    for i in 0..40 {
        let sent = Instant::now();
        state(
            &env,
            "tile",
            &format!("{},5", 10 + i),
            now(),
            json!({"q": 10 + i, "r": 5, "owner": bob, "kingdom": null, "tile_class": "frontier"}),
        );
        wait("tile update", || {
            seen.lock().unwrap().iter().any(|(q, _)| *q == 10 + i)
        });
        let at = seen
            .lock()
            .unwrap()
            .iter()
            .find(|(q, _)| *q == 10 + i)
            .unwrap()
            .1;
        latencies.push(at.duration_since(sent));
    }
    latencies.sort();
    let p = |n: usize| latencies[latencies.len() * n / 100];
    eprintln!(
        "update latency (call -> subscriber), loopback: p50 {:?} p95 {:?} max {:?}",
        p(50),
        p(95),
        latencies.last().unwrap()
    );
    assert!(p(95) < Duration::from_millis(500));
    assert_eq!(
        a.tile_count(),
        3 + 40,
        "every client receives every public change"
    );

    state(
        &env,
        "building",
        &ann_building,
        now(),
        json!({"owner": ann, "q": 0, "r": 0, "kind": 1, "level": 2}),
    );
    wait("building level update", || {
        a.conn.db.my_buildings().iter().any(|x| x.level == 2)
    });

    // ---- alliance visibility: map shares armies, full also buildings --------
    let grant_id = format!("{bob}:{ann}");
    state(
        &env,
        "grant",
        &grant_id,
        now(),
        json!({"viewer": bob, "owner": ann, "level": "map"}),
    );
    wait("bob sees ann's army", || {
        b.conn.db.shared_armies().count() == 1
    });
    assert_eq!(
        b.conn.db.shared_buildings().count(),
        0,
        "map level hides buildings"
    );
    state(
        &env,
        "grant",
        &grant_id,
        now(),
        json!({"viewer": bob, "owner": ann, "level": "full"}),
    );
    wait("bob sees ann's building", || {
        b.conn.db.shared_buildings().count() == 1
    });
    deliver(
        &env,
        "state.grant",
        &format!("t:del:{}", rand_suffix()),
        json!({"entity": "grant", "op": "delete", "id": grant_id, "version": now(), "data": null}),
    )
    .unwrap();
    wait("revocation", || {
        b.conn.db.shared_buildings().count() == 0 && b.conn.db.shared_armies().count() == 0
    });

    // ---- reconnection: same identity, state resynced ------------------------
    let token = a.token.clone();
    let identity = a.identity;
    a.conn.disconnect().unwrap();
    drop(a);
    state(
        &env,
        "tile",
        "99,99",
        now(),
        json!({"q": 99, "r": 99, "owner": ann, "kingdom": null, "tile_class": "frontier"}),
    ); // while offline
    let a2 = connect(&env, &ann, Some(token));
    assert_eq!(
        a2.identity, identity,
        "the saved token resumes the same identity"
    );
    wait("catch-up after reconnect", || {
        a2.conn
            .db
            .tile_owner()
            .tile()
            .find(&tile_key(99, 99))
            .is_some()
    });
    assert_eq!(a2.tile_count(), 3 + 40 + 1);
    assert_eq!(
        a2.conn.db.my_buildings().count(),
        1,
        "private views are restored"
    );
}
