//! Live world state from the SpacetimeDB mirror (read-only).
//!
//! A background thread owns the SDK connection (connect, link identity,
//! subscribe, reconnect with the saved token) and publishes small snapshots
//! to the Bevy world over a channel. Nothing here changes game state: intents
//! still go to the REST API, and PostgreSQL stays authoritative.
//!
//! Dev builds bake the connection in at compile time (`TOL_LIVE_URL`,
//! `TOL_LIVE_DB`, `TOL_LIVE_PLAYER`, `TOL_LIVE_EXPIRES`, `TOL_LIVE_MAC`); a
//! production client would fetch a link from `POST /api/v1/mirror/link`.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use bevy::prelude::*;
use tol_stdb_client::{
    DbContext, LinkToken, Session, Table, TableWithPrimaryKey, module_bindings::*,
};

/// Where a tile is and who holds it, for tiles near the map view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveTile {
    pub q: i32,
    pub r: i32,
    pub mine: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub connected: bool,
    pub status: String,
    pub tiles_total: usize,
    pub tiles: Vec<LiveTile>,
    pub my_buildings: usize,
    pub my_armies: usize,
    pub shared_buildings: usize,
    pub shared_armies: usize,
    pub rtt_ms: Option<f32>,
    pub reconnects: u32,
}

#[derive(Resource, Default)]
pub struct LiveState {
    pub current: Snapshot,
    shared: Option<Arc<Mutex<Snapshot>>>,
}

#[derive(Clone)]
struct Config {
    url: &'static str,
    db: &'static str,
    player: &'static str,
    expires: i64,
    mac: &'static str,
}

fn config() -> Option<Config> {
    Some(Config {
        url: option_env!("TOL_LIVE_URL")?,
        db: option_env!("TOL_LIVE_DB")?,
        player: option_env!("TOL_LIVE_PLAYER")?,
        expires: option_env!("TOL_LIVE_EXPIRES")?.parse().ok()?,
        mac: option_env!("TOL_LIVE_MAC")?,
    })
}

pub struct LivePlugin;

impl Plugin for LivePlugin {
    fn build(&self, app: &mut App) {
        let mut state = LiveState::default();
        match config() {
            Some(config) => {
                let shared = Arc::new(Mutex::new(Snapshot {
                    status: "connecting".into(),
                    ..Snapshot::default()
                }));
                state.shared = Some(shared.clone());
                std::thread::Builder::new()
                    .name("live-state".into())
                    .spawn(move || run(config, shared))
                    .expect("spawn live-state thread");
            }
            None => state.current.status = "live state off".into(),
        }
        app.insert_resource(state).add_systems(Update, pull);
    }
}

fn pull(mut state: ResMut<LiveState>) {
    if let Some(shared) = state.shared.clone()
        && let Ok(latest) = shared.lock()
    {
        state.current = latest.clone();
    }
}

/// Connect and stay connected; every failure is retried with the saved token.
fn run(config: Config, out: Arc<Mutex<Snapshot>>) {
    let mut token: Option<String> = None;
    let mut reconnects = 0_u32;
    loop {
        publish_status(&out, "connecting", reconnects);
        match connect_with_deadline(&config, token.clone()) {
            Ok(session) => {
                token = Some(session.token.clone());
                if session
                    .link(&LinkToken {
                        player_id: config.player.to_string(),
                        expires_unix: config.expires,
                        mac: config.mac.to_string(),
                    })
                    .is_err()
                {
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
                session.subscribe();
                info!("live state connected as {}", session.identity);
                serve(&session, &out, reconnects);
                warn!("live state connection lost; reconnecting");
            }
            Err(error) => warn!("live state connect failed: {error}"),
        }
        reconnects += 1;
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// A connection attempt that cannot hang the loop: while the app is in the
/// background Android may stall new sockets for as long as it likes, and the SDK
/// has no connect timeout of its own. An abandoned attempt finishes (or fails)
/// on its own thread and is dropped.
fn connect_with_deadline(config: &Config, token: Option<String>) -> Result<Session, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (url, db) = (config.url, config.db);
    std::thread::Builder::new()
        .name("live-connect".into())
        .spawn(move || {
            let _ = tx.send(Session::connect(url, db, token));
        })
        .map_err(|e| e.to_string())?;
    rx.recv_timeout(Duration::from_secs(8))
        .map_err(|_| "connect attempt timed out".to_string())?
}

fn publish_status(out: &Arc<Mutex<Snapshot>>, status: &str, reconnects: u32) {
    if let Ok(mut snapshot) = out.lock() {
        snapshot.connected = false;
        snapshot.status = status.into();
        snapshot.reconnects = reconnects;
    }
}

fn serve(session: &Session, out: &Arc<Mutex<Snapshot>>, reconnects: u32) {
    let me = session.identity;
    let pong_at = Arc::new(Mutex::new(None::<(u64, Instant)>));
    {
        let on_insert = pong_at.clone();
        session.conn.db.pong().on_insert(move |_, row| {
            if row.identity == me {
                *on_insert.lock().unwrap() = Some((row.nonce, Instant::now()));
            }
        });
        let on_update = pong_at.clone();
        session.conn.db.pong().on_update(move |_, _, row| {
            if row.identity == me {
                *on_update.lock().unwrap() = Some((row.nonce, Instant::now()));
            }
        });
    }
    session
        .conn
        .subscription_builder()
        .subscribe(["SELECT * FROM pong"]);

    let dropped: &AtomicBool = &session.disconnected;
    let mut nonce = 0_u64;
    let mut sent: Option<(u64, Instant)> = None;
    let mut rtt_ms = None;
    let mut last_ping = Instant::now() - Duration::from_secs(10);
    while !dropped.load(Ordering::SeqCst) {
        if last_ping.elapsed() >= Duration::from_secs(5) {
            nonce += 1;
            if session.conn.reducers.ping(nonce).is_ok() {
                sent = Some((nonce, Instant::now()));
            }
            last_ping = Instant::now();
        }
        if let (Some((n, at)), Some((got, arrived))) = (sent, *pong_at.lock().unwrap())
            && n == got
        {
            rtt_ms = Some(arrived.duration_since(at).as_secs_f32() * 1000.0);
            sent = None;
        }
        let synced = session.synced.load(Ordering::SeqCst);
        let mut tiles = Vec::new();
        let mut mine = 0;
        if synced {
            for row in session.conn.db.tile_owner().iter() {
                let is_mine = session
                    .conn
                    .db
                    .my_buildings()
                    .iter()
                    .any(|b| b.q == row.q && b.r == row.r);
                if is_mine {
                    mine += 1;
                }
                if (row.q - 8).abs() <= 8 && (row.r - 8).abs() <= 8 {
                    tiles.push(LiveTile {
                        q: row.q,
                        r: row.r,
                        mine: is_mine,
                    });
                }
            }
        }
        let _ = mine;
        if let Ok(mut snapshot) = out.lock() {
            *snapshot = Snapshot {
                connected: synced,
                status: if synced { "live" } else { "syncing" }.into(),
                tiles_total: session.tile_count(),
                tiles,
                my_buildings: session.conn.db.my_buildings().count() as usize,
                my_armies: session.conn.db.my_armies().count() as usize,
                shared_buildings: session.conn.db.shared_buildings().count() as usize,
                shared_armies: session.conn.db.shared_armies().count() as usize,
                rtt_ms,
                reconnects,
            };
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[derive(Component)]
pub struct LiveHud;

/// A small status line, and a tint on tiles somebody holds.
pub fn hud(state: Res<LiveState>, mut text: Query<&mut Text, With<LiveHud>>) {
    let s = &state.current;
    if let Ok(mut text) = text.single_mut() {
        text.0 = format!(
            "{} | tiles {} | bld {} (+{} ally) | armies {} (+{}) | rtt {} | reconnects {}",
            s.status,
            s.tiles_total,
            s.my_buildings,
            s.shared_buildings,
            s.my_armies,
            s.shared_armies,
            s.rtt_ms.map_or("-".into(), |v| format!("{v:.0}ms")),
            s.reconnects
        );
    }
}
