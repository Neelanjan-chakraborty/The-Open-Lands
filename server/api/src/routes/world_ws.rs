//! The world WebSocket: every connected player's builders at about 10 Hz, and a hint when the world changed.
//!
//! One task per socket, no per-message database work: it reads the player's own builder reports into the
//! in-memory hub, and on a 100 ms tick sends the others' builders only if the hub's version moved. World changes
//! (a successful write to the economy, armies or territory) become one coalesced hint per 250 ms.

use std::time::{Duration, Instant};

use axum::{
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::IntoResponse,
};
use tokio::sync::broadcast::error::RecvError;
use tol_protocol::presence::{FRAME_DIRTY, decode_client, encode_snapshot};

use crate::{auth::AuthUser, state::AppState};

const TICK: Duration = Duration::from_millis(100);
const DIRTY_EVERY: Duration = Duration::from_millis(250);

pub async fn world_socket(
    upgrade: WebSocketUpgrade,
    State(state): State<AppState>,
    user: AuthUser,
) -> impl IntoResponse {
    // a report is at most 2 + 16 * 12 bytes
    upgrade
        .max_message_size(1024)
        .on_upgrade(move |socket| run(socket, state, user.player_id.as_uuid()))
}

async fn run(mut socket: WebSocket, state: AppState, player: uuid::Uuid) {
    let hub = state.presence.clone();
    hub.connect(player);
    let mut dirty = hub.subscribe_dirty();
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut sent_version = u64::MAX;
    let mut dirty_pending = false;
    let mut last_dirty = Instant::now() - DIRTY_EVERY;
    let mut ticks = 0_u32;
    loop {
        tokio::select! {
            message = socket.recv() => match message {
                Some(Ok(Message::Binary(frame))) => {
                    if let Some(marks) = decode_client(&frame) {
                        hub.report(player, marks);
                    }
                }
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
            _ = tick.tick() => {
                ticks = ticks.wrapping_add(1);
                if ticks.is_multiple_of(20) {
                    hub.reap();
                }
                let version = hub.version();
                if version != sent_version {
                    sent_version = version;
                    let frame = encode_snapshot(&hub.others(player));
                    if socket.send(Message::Binary(frame.into())).await.is_err() {
                        break;
                    }
                }
                if dirty_pending && last_dirty.elapsed() >= DIRTY_EVERY {
                    dirty_pending = false;
                    last_dirty = Instant::now();
                    if socket.send(Message::Binary(vec![FRAME_DIRTY].into())).await.is_err() {
                        break;
                    }
                }
            }
            hint = dirty.recv() => match hint {
                Ok(()) | Err(RecvError::Lagged(_)) => dirty_pending = true,
                Err(RecvError::Closed) => break,
            },
        }
    }
    hub.disconnect(player);
}
