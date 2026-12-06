//! Read-only live-state client for The Open Lands' SpacetimeDB mirror.
//!
//! Transport only: it connects, proves which player it is, subscribes, and
//! hands rows to the caller. It contains no game rules and sends no game
//! intents (those still go to the REST API / battle WebSocket, which stay
//! authoritative). Kept outside the game workspace so the SDK's dependency
//! tree does not touch the server build.

pub mod module_bindings;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use hmac::{Hmac, Mac};
use sha2::Sha256;
use spacetimedb_sdk::Identity;

pub use module_bindings::*;
pub use spacetimedb_sdk::{DbContext, Table, TableWithPrimaryKey};

/// What the game API hands a signed-in player so they can link a SpacetimeDB
/// identity to their player (`POST /api/v1/mirror/link`).
#[derive(Debug, Clone)]
pub struct LinkToken {
    pub player_id: String,
    pub expires_unix: i64,
    pub mac: String,
}

/// The signature the API issues; exposed so tests (and the API) share one definition.
#[must_use]
pub fn sign_link(secret: &str, player_id: &str, expires_unix: i64) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(format!("{player_id}|{expires_unix}").as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// The subscription set: public world state plus the caller's own and
/// ally-shared views.
pub const SUBSCRIPTIONS: &[&str] = &[
    "SELECT * FROM tile_owner",
    "SELECT * FROM province",
    "SELECT * FROM settlement",
    "SELECT * FROM kingdom",
    "SELECT * FROM kingdom_member",
    "SELECT * FROM alliance",
    "SELECT * FROM player",
    "SELECT * FROM world_event",
    "SELECT * FROM my_buildings",
    "SELECT * FROM my_armies",
    "SELECT * FROM my_resources",
    "SELECT * FROM shared_buildings",
    "SELECT * FROM shared_armies",
];

pub struct Session {
    pub conn: module_bindings::DbConnection,
    pub identity: Identity,
    pub token: String,
    /// Set once the first full snapshot has been applied.
    pub synced: Arc<AtomicBool>,
    /// Set when the connection drops; the caller decides when to reconnect.
    pub disconnected: Arc<AtomicBool>,
}

impl Session {
    /// Connect (anonymously, or resuming with a saved `token`), and wait for
    /// the connection to be established.
    pub fn connect(url: &str, database: &str, token: Option<String>) -> Result<Self, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let disconnected = Arc::new(AtomicBool::new(false));
        let dropped = disconnected.clone();
        let builder = module_bindings::DbConnection::builder()
            .with_uri(url)
            .with_database_name(database)
            .with_token(token)
            .on_connect(move |_, identity, token| {
                let _ = tx.send((identity, token.to_string()));
            })
            .on_connect_error(|_, error| eprintln!("connect error: {error}"))
            .on_disconnect(move |_, error| {
                dropped.store(true, Ordering::SeqCst);
                if let Some(error) = error {
                    eprintln!("disconnected: {error}");
                }
            });
        let conn = builder.build().map_err(|e| e.to_string())?;
        conn.run_threaded();
        let (identity, token) = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .map_err(|_| "timed out connecting".to_string())?;
        Ok(Self {
            conn,
            identity,
            token,
            synced: Arc::new(AtomicBool::new(false)),
            disconnected,
        })
    }

    /// Prove which player this identity is. The mirror checks the signature.
    pub fn link(&self, link: &LinkToken) -> Result<(), String> {
        self.conn
            .reducers
            .link_identity(link.player_id.clone(), link.expires_unix, link.mac.clone())
            .map_err(|e| e.to_string())
    }

    /// Subscribe to [`SUBSCRIPTIONS`]; `synced` flips when the initial state arrived.
    pub fn subscribe(&self) {
        let synced = self.synced.clone();
        self.conn
            .subscription_builder()
            .on_applied(move |_| synced.store(true, Ordering::SeqCst))
            .on_error(|_, error| eprintln!("subscription error: {error}"))
            .subscribe(SUBSCRIPTIONS.to_vec());
    }

    pub fn tile_count(&self) -> usize {
        self.conn.db.tile_owner().count() as usize
    }
}
