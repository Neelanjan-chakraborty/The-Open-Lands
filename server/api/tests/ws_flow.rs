//! End-to-end WebSocket test with real clients against the real router and a
//! live PostgreSQL. Skipped unless `DATABASE_URL` is set.

use std::{net::SocketAddr, sync::Arc, time::Duration};

use chrono::{TimeDelta, Utc};
use futures_util::{SinkExt, StreamExt};
use sqlx::postgres::PgPoolOptions;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};
use tol_api::{AppConfig, AppState, auth::jwt};
use tol_config::{EconomyConfig, ProtectionConfig, WorldConfig};
use tol_model::{PlayerId, Troops};
use tol_protocol::LiveServerMessage;
use tol_world::{Clock, ManualClock, WorldService, ensure_world};
use uuid::Uuid;

type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

const SECRET: &str = "ws-test-secret-0123456789abcdef0123456789abcdef";

struct Player {
    id: PlayerId,
    token: String,
    center: tol_model::AxialCoord,
}

/// Troops are trained in buildings, so tests that recruit first get one of each training building (finished,
/// inserted directly on free land the player owns, so no build time is spent).
trait RecruitTrained {
    async fn recruit_trained(
        &self,
        player: PlayerId,
        name: Option<String>,
        troops: Troops,
    ) -> Result<tol_world::RecruitOutcome, tol_world::MilitaryError>;
}

impl RecruitTrained for WorldService {
    async fn recruit_trained(
        &self,
        player: PlayerId,
        name: Option<String>,
        troops: Troops,
    ) -> Result<tol_world::RecruitOutcome, tol_world::MilitaryError> {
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
        self.recruit(player, name, troops).await
    }
}

async fn add_player(pool: &sqlx::PgPool, service: &WorldService, clock: &ManualClock) -> Player {
    let user = Uuid::now_v7();
    let id = PlayerId::new();
    sqlx::query(
        "INSERT INTO users (id, username, username_lower, password_hash) VALUES ($1, $2, $2, 'x')",
    )
    .bind(user)
    .bind(format!("u{}", user.simple()))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO players (id, user_id, world_id, display_name, civilization) VALUES ($1, $2, $3, 'Tester', 'Test')",
    )
    .bind(id.as_uuid())
    .bind(user)
    .bind(service.record().id)
    .execute(pool)
    .await
    .unwrap();
    let founded = service
        .found_settlement(id, "Camp".into(), None, clock.now() - TimeDelta::hours(1))
        .await
        .unwrap();
    let (token, _) = jwt::issue(SECRET, user, id.as_uuid(), Duration::from_secs(3_600)).unwrap();
    Player {
        id,
        token,
        center: founded.settlement.coord,
    }
}

async fn connect(
    addr: SocketAddr,
    token: Option<&str>,
) -> Result<Socket, tokio_tungstenite::tungstenite::Error> {
    connect_to(addr, "/api/v1/battles/live/ws", token).await
}

async fn connect_to(
    addr: SocketAddr,
    path: &str,
    token: Option<&str>,
) -> Result<Socket, tokio_tungstenite::tungstenite::Error> {
    let mut request = format!("ws://{addr}{path}").into_client_request().unwrap();
    if let Some(token) = token {
        request
            .headers_mut()
            .insert("authorization", format!("Bearer {token}").parse().unwrap());
    }
    connect_async(request).await.map(|(socket, _)| socket)
}

async fn next(socket: &mut Socket) -> LiveServerMessage {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("the server answers in time")
            .expect("the socket stays open")
            .expect("a readable frame");
        if let Message::Text(text) = message {
            return serde_json::from_str(&text).expect("a valid server message");
        }
    }
}

async fn until_tick(socket: &mut Socket, battle: Uuid, tick: i64) {
    loop {
        match next(socket).await {
            LiveServerMessage::Snapshot {
                battle_id,
                snapshot,
            } => {
                assert_eq!(battle_id, Some(battle));
                if snapshot.tick >= tick {
                    return;
                }
            }
            other => panic!("expected snapshots, got {other:?}"),
        }
    }
}

async fn send(socket: &mut Socket, text: &str) {
    socket
        .send(Message::Text(text.to_string().into()))
        .await
        .unwrap();
}

async fn boot(
    mirror: Option<tol_api::config::MirrorLink>,
) -> Option<(sqlx::PgPool, Arc<ManualClock>, WorldService, SocketAddr)> {
    let url = std::env::var("DATABASE_URL").ok()?;
    let pool = PgPoolOptions::new()
        .max_connections(24)
        .connect(&url)
        .await
        .unwrap();
    sqlx::migrate!("../../database/migrations")
        .run(&pool)
        .await
        .unwrap();
    let world = ensure_world(
        &pool,
        &format!("ws-{}", Uuid::new_v4()),
        &WorldConfig::default(),
    )
    .await
    .unwrap();
    let clock = Arc::new(ManualClock::new(Utc::now() + TimeDelta::hours(25)));
    let service = WorldService::new(pool.clone(), world, EconomyConfig::default())
        .with_clock(clock.clone())
        .with_manual_live();

    let config = AppConfig {
        app_env: "test".into(),
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        database_url: url,
        jwt_secret: SECRET.into(),
        jwt_ttl: Duration::from_secs(3_600),
        refresh_ttl: Duration::from_secs(86_400),
        world_name: "ws".into(),
        world: WorldConfig::default(),
        economy: EconomyConfig::default(),
        protection: ProtectionConfig::default(),
        cors_origins: vec!["*".into()],
        rate_limit_per_second: 1_000,
        rate_limit_burst: 1_000,
        log_json: false,
        google: tol_api::auth::google::GoogleMode::Dev,
        mirror,
    };
    let app = tol_api::app(AppState::new(
        pool.clone(),
        Arc::new(config),
        service.clone(),
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });

    Some((pool, clock, service, addr))
}

#[tokio::test]
async fn real_clients_play_a_live_battle_over_websockets() {
    let Some((pool, clock, service, addr)) = boot(None).await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let attacker = add_player(&pool, &service, &clock).await;
    let defender = add_player(&pool, &service, &clock).await;
    for player in [&attacker, &defender] {
        sqlx::query("UPDATE player_resources SET amount = 1000 WHERE player_id = $1")
            .bind(player.id.as_uuid())
            .execute(&pool)
            .await
            .ok();
    }
    service.economy_snapshot(attacker.id).await.unwrap();
    service.economy_snapshot(defender.id).await.unwrap();
    sqlx::query("UPDATE player_resources SET amount = 1000 WHERE player_id = ANY($1)")
        .bind([attacker.id.as_uuid(), defender.id.as_uuid()].as_slice())
        .execute(&pool)
        .await
        .unwrap();
    service.declare_war(attacker.id, defender.id).await.unwrap();
    service
        .recruit_trained(defender.id, Some("Guard".into()), Troops::new(8, 0, 0))
        .await
        .unwrap();
    let marching = service
        .recruit_trained(attacker.id, None, Troops::new(0, 0, 6))
        .await
        .unwrap()
        .army;
    clock.advance(TimeDelta::seconds(11));
    let order = service
        .move_army(attacker.id, marching.id, defender.center)
        .await
        .unwrap();

    // 1. Authentication is required.
    assert!(connect(addr, None).await.is_err(), "no token, no socket");
    assert!(
        connect(addr, Some("not-a-token")).await.is_err(),
        "a bad token is refused"
    );

    // 2. Two clients connect at once and wait for a match.
    let mut a = connect(addr, Some(&attacker.token))
        .await
        .expect("attacker connects");
    let mut b = connect(addr, Some(&defender.token))
        .await
        .expect("defender connects");
    assert!(matches!(next(&mut a).await, LiveServerMessage::Waiting));
    assert!(matches!(next(&mut b).await, LiveServerMessage::Waiting));

    // 3. The clash opens at once for both of them.
    let arrival = order.arrives_at.unwrap();
    clock.advance(arrival - clock.now() + TimeDelta::seconds(1));
    service.resolve_due_arrivals().await.unwrap();
    let battle_id = match next(&mut a).await {
        LiveServerMessage::Battle {
            battle_id,
            side,
            snapshot,
        } => {
            assert_eq!(side, tol_core::realtime::Side::Attacker);
            assert!(snapshot.is_some());
            battle_id
        }
        other => panic!("expected a battle, got {other:?}"),
    };
    match next(&mut b).await {
        LiveServerMessage::Battle {
            battle_id: same,
            side,
            ..
        } => {
            assert_eq!(same, battle_id);
            assert_eq!(side, tol_core::realtime::Side::Defender);
        }
        other => panic!("expected a battle, got {other:?}"),
    }

    // 4. Orders: garbage and out-of-turn input are refused, real orders accepted.
    send(&mut a, "this is not json").await;
    assert!(
        matches!(next(&mut a).await, LiveServerMessage::Error { message } if message.contains("unreadable"))
    );
    send(&mut a, r#"{"squad":"dragon","action":{"type":"ability"}}"#).await;
    assert!(
        matches!(next(&mut a).await, LiveServerMessage::Error { .. }),
        "unknown squad kinds are rejected"
    );
    let hold = r#"{"squad":"cavalry","action":{"type":"order","order":{"type":"hold"}}}"#;
    for _ in 0..10 {
        send(&mut a, hold).await;
    }
    send(&mut a, hold).await;
    assert!(
        matches!(next(&mut a).await, LiveServerMessage::Error { message } if message.contains("too quickly")),
        "the eleventh order in one second is refused"
    );
    // A second later the limit has reset and a real order goes through.
    service.advance_live(battle_id, 21).await.unwrap();
    until_tick(&mut a, battle_id, 20).await;
    until_tick(&mut b, battle_id, 20).await;
    send(
        &mut a,
        r#"{"squad":"cavalry","action":{"type":"order","order":{"type":"retreat"}}}"#,
    )
    .await;
    // A squad the player does not have is rejected by the engine, never applied.
    send(&mut b, r#"{"squad":"archer","action":{"type":"ability"}}"#).await;

    // 5. The server steps the simulation; both clients see every snapshot.
    tokio::time::sleep(Duration::from_millis(100)).await;
    service.advance_live(battle_id, 6).await.unwrap();
    until_tick(&mut a, battle_id, 26).await;
    until_tick(&mut b, battle_id, 26).await;
    let applied: i64 = sqlx::query_scalar(
        "SELECT jsonb_array_length(commands)::bigint FROM live_battles WHERE id = $1",
    )
    .bind(battle_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        applied >= 1,
        "the accepted order is persisted in the command log"
    );

    // 6. The defender drops and comes back: the battle and its state are resent.
    let tick_before = service.live_snapshot(battle_id).unwrap().tick;
    drop(b);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut b = connect(addr, Some(&defender.token))
        .await
        .expect("reconnects");
    assert!(matches!(next(&mut b).await, LiveServerMessage::Waiting));
    match next(&mut b).await {
        LiveServerMessage::Battle {
            battle_id: id,
            snapshot,
            ..
        } => {
            assert_eq!(id, battle_id);
            assert!(
                snapshot.unwrap().tick >= tick_before,
                "recovered the live state"
            );
        }
        other => panic!("expected the battle again, got {other:?}"),
    }

    // 7. The fight ends, is applied once, and both clients are told.
    let mut finished = false;
    for _ in 0..80 {
        if service.advance_live(battle_id, 50).await.unwrap() {
            finished = true;
            break;
        }
    }
    assert!(finished);
    let mut a_done = false;
    let mut b_done = false;
    for _ in 0..400 {
        if a_done && b_done {
            break;
        }
        if !a_done && matches!(next(&mut a).await, LiveServerMessage::Finished { .. }) {
            a_done = true;
        }
        if !b_done && matches!(next(&mut b).await, LiveServerMessage::Finished { .. }) {
            b_done = true;
        }
    }
    assert!(
        a_done && b_done,
        "both clients receive the end of the battle"
    );
    let reports = service.battles(attacker.id, 5).await.unwrap();
    assert_eq!(reports.len(), 1, "applied exactly once");
    assert_eq!(reports[0].mode, "live");

    // 8. After the fight, orders are refused rather than applied.
    send(&mut a, hold).await;
    // a last snapshot or the end of the battle may still be in flight: the refusal comes after them
    let mut refused = false;
    for _ in 0..8 {
        if matches!(next(&mut a).await, LiveServerMessage::Error { message } if message.contains("not in a battle"))
        {
            refused = true;
            break;
        }
    }
    assert!(refused, "orders after the fight are refused");
}

/// Many simultaneous sockets, a reconnect storm, and delivery latency.
#[tokio::test]
async fn many_clients_stay_in_sync_through_a_reconnect_storm() {
    let Some((pool, clock, service, addr)) = boot(None).await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    const PAIRS: usize = 8;
    let mut pairs = Vec::new();
    while pairs.len() < PAIRS {
        let attacker = add_player(&pool, &service, &clock).await;
        let defender = add_player(&pool, &service, &clock).await;
        service.economy_snapshot(attacker.id).await.unwrap();
        service.economy_snapshot(defender.id).await.unwrap();
        sqlx::query("UPDATE player_resources SET amount = 1000 WHERE player_id = ANY($1)")
            .bind([attacker.id.as_uuid(), defender.id.as_uuid()].as_slice())
            .execute(&pool)
            .await
            .unwrap();
        service.declare_war(attacker.id, defender.id).await.unwrap();
        service
            .recruit_trained(defender.id, Some("Guard".into()), Troops::new(8, 0, 0))
            .await
            .unwrap();
        let army = service
            .recruit_trained(attacker.id, None, Troops::new(0, 0, 6))
            .await
            .unwrap()
            .army;
        clock.advance(TimeDelta::seconds(11));
        // Terrain can wall two spawns apart; such a pair is simply replaced.
        let Ok(march) = service
            .move_army(attacker.id, army.id, defender.center)
            .await
        else {
            continue;
        };
        pairs.push((attacker, defender, march.arrives_at.unwrap()));
    }

    // Everyone connects at the same moment.
    let mut sockets = Vec::new();
    for (a, d, _) in &pairs {
        let (sa, sd) = tokio::join!(connect(addr, Some(&a.token)), connect(addr, Some(&d.token)));
        sockets.push((sa.expect("attacker"), sd.expect("defender")));
    }
    for (a, d) in &mut sockets {
        assert!(matches!(next(a).await, LiveServerMessage::Waiting));
        assert!(matches!(next(d).await, LiveServerMessage::Waiting));
    }

    let last = pairs.iter().map(|p| p.2).max().unwrap();
    clock.advance(last - clock.now() + TimeDelta::seconds(1));
    service.resolve_due_arrivals().await.unwrap();
    let mut battles = Vec::new();
    for (a, d) in &mut sockets {
        let LiveServerMessage::Battle { battle_id, .. } = next(a).await else {
            panic!("expected a battle");
        };
        assert!(matches!(next(d).await, LiveServerMessage::Battle { .. }));
        battles.push(battle_id);
    }

    // Half of the defenders drop and come back while every battle advances.
    let mut reconnected = Vec::new();
    let mut kept = Vec::new();
    for (i, (a, d)) in sockets.into_iter().enumerate() {
        if i % 2 == 0 {
            drop(d);
            let token = &pairs[i].1.token;
            let mut fresh = connect(addr, Some(token)).await.expect("reconnects");
            assert!(matches!(next(&mut fresh).await, LiveServerMessage::Waiting));
            let LiveServerMessage::Battle {
                battle_id,
                snapshot,
                ..
            } = next(&mut fresh).await
            else {
                panic!("a reconnecting client is put back in its battle");
            };
            assert_eq!(battle_id, battles[i]);
            assert!(snapshot.is_some(), "state recovered on reconnect");
            reconnected.push((a, fresh));
        } else {
            kept.push((a, d));
        }
    }

    let started = std::time::Instant::now();
    let steps =
        futures_util::future::join_all(battles.iter().map(|id| service.advance_live(*id, 40)))
            .await;
    assert!(steps.iter().all(Result::is_ok));
    let mut latencies = Vec::new();
    let all = reconnected.iter_mut().chain(kept.iter_mut());
    for (a, d) in all {
        for socket in [a, d] {
            loop {
                let LiveServerMessage::Snapshot { snapshot, .. } = next(socket).await else {
                    panic!("expected snapshots");
                };
                if snapshot.tick >= 40 {
                    latencies.push(started.elapsed());
                    break;
                }
            }
        }
    }
    latencies.sort();
    let p95 = latencies[latencies.len() * 95 / 100];
    eprintln!(
        "clients: {}, p50 {:?}, p95 {:?}, max {:?}",
        latencies.len(),
        latencies[latencies.len() / 2],
        p95,
        latencies.last().unwrap()
    );
    assert_eq!(
        latencies.len(),
        PAIRS * 2,
        "every client received the final tick"
    );
    assert!(
        p95 < Duration::from_secs(2),
        "delivery stays fast under load"
    );
}

/// The API's signed link is accepted by the real SpacetimeDB module, and a
/// forged or expired one is not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_link_token_is_accepted_by_the_real_mirror_module() {
    let (Ok(url), Ok(db), Ok(owner), Ok(secret)) = (
        std::env::var("STDB_URL"),
        std::env::var("STDB_DB"),
        std::env::var("STDB_OWNER_TOKEN"),
        std::env::var("STDB_LINK_SECRET"),
    ) else {
        eprintln!("STDB_* not set; skipping");
        return;
    };
    assert!(db.contains("test"));
    let mirror = tol_api::config::MirrorLink {
        secret: secret.clone(),
        public_url: url.clone(),
        database: db.clone(),
        ttl: Duration::from_secs(300),
    };
    let Some((pool, clock, service, addr)) = boot(Some(mirror)).await else {
        return;
    };
    let player = add_player(&pool, &service, &clock).await;

    let http = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut response = http
        .post(&format!("http://{addr}/api/v1/mirror/link"))
        .header("Authorization", &format!("Bearer {}", player.token))
        .send("")
        .unwrap();
    assert_eq!(response.status(), 200);
    let link: tol_protocol::MirrorLinkResponse = response.body_mut().read_json().unwrap();
    assert_eq!(link.player_id, player.id.as_uuid());
    assert_eq!(link.database, db);
    let mut anonymous = http
        .post(&format!("http://{addr}/api/v1/mirror/link"))
        .send("")
        .unwrap();
    assert_eq!(anonymous.status(), 401, "linking needs a signed-in player");
    let _ = anonymous.body_mut().read_to_string();

    let call = |player_id: &str, expires: i64, mac: &str| {
        let mut response = http
            .post(&format!("{url}/v1/database/{db}/call/link_identity"))
            .header("Content-Type", "application/json")
            .send(serde_json::json!([player_id, expires, mac]).to_string())
            .unwrap();
        (
            response.status().as_u16(),
            response.body_mut().read_to_string().unwrap_or_default(),
        )
    };
    let (status, body) = call(&link.player_id.to_string(), link.expires_unix, &link.mac);
    assert_eq!(status, 200, "{body}");
    let (status, body) = call(
        &link.player_id.to_string(),
        link.expires_unix,
        &"00".repeat(32),
    );
    assert_ne!(status, 200);
    assert!(body.contains("rejected"), "{body}");
    let (status, body) = call(
        &link.player_id.to_string(),
        link.expires_unix + 1,
        &link.mac,
    );
    assert_ne!(
        status, 200,
        "a signature does not transfer to another expiry: {body}"
    );
    let stale = chrono::Utc::now().timestamp() - 10;
    let mac = tol_api::mirror::link_mac(&secret, &link.player_id.to_string(), stale);
    let (status, body) = call(&link.player_id.to_string(), stale, &mac);
    assert_ne!(status, 200);
    assert!(body.contains("expired"), "{body}");

    // The accepted link really was recorded against the caller's identity.
    let mut rows = http
        .post(&format!("{url}/v1/database/{db}/sql"))
        .header("Authorization", &format!("Bearer {owner}"))
        .send(format!(
            "SELECT player_id FROM identity_link WHERE player_id = '{}'",
            link.player_id
        ))
        .unwrap();
    let rows: serde_json::Value = rows.body_mut().read_json().unwrap();
    assert_eq!(rows[0]["rows"].as_array().unwrap().len(), 1);
}

/// The next presence snapshot (binary frame) on a world socket.
async fn next_snapshot(socket: &mut Socket) -> Vec<tol_protocol::presence::RemoteCrewDto> {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("the server answers in time")
            .expect("the socket stays open")
            .expect("a readable frame");
        if let Message::Binary(frame) = message
            && let Some(snapshot) = tol_protocol::presence::decode_snapshot(&frame)
        {
            return snapshot;
        }
    }
}

#[tokio::test]
async fn the_world_socket_relays_builders_between_players() {
    use tol_protocol::presence::{CrewMarkDto, encode_client};

    let Some((pool, clock, service, addr)) = boot(None).await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let a = add_player(&pool, &service, &clock).await;
    let b = add_player(&pool, &service, &clock).await;
    assert!(
        connect_to(addr, "/api/v1/live/world", None).await.is_err(),
        "the world socket needs a token"
    );
    let mut sa = connect_to(addr, "/api/v1/live/world", Some(&a.token))
        .await
        .unwrap();
    let mut sb = connect_to(addr, "/api/v1/live/world", Some(&b.token))
        .await
        .unwrap();
    let mark = CrewMarkDto {
        id: 3,
        x: 120.5,
        y: -40.0,
        action: 2,
        back: true,
        flip: false,
        carry: 2,
    };
    sa.send(Message::binary(encode_client(&[mark])))
        .await
        .unwrap();
    // B hears about A's builder (earlier snapshots may still be empty)
    let seen = loop {
        let snapshot = next_snapshot(&mut sb).await;
        if let Some(other) = snapshot.into_iter().next() {
            break other;
        }
    };
    assert_eq!(seen.player_id, a.id.as_uuid());
    assert_eq!(seen.crew, vec![mark]);
    // A leaves: B is told A's builders are gone
    drop(sa);
    loop {
        if next_snapshot(&mut sb).await.is_empty() {
            break;
        }
    }
    // garbage from a client is ignored, not fatal
    sb.send(Message::binary(vec![9, 9, 9])).await.unwrap();
    sb.send(Message::binary(encode_client(&[]))).await.unwrap();
}
