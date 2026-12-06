//! WebSocket transport for real-time battles.
//!
//! The socket only carries intents in and snapshots out. Every order is
//! validated and rate limited by the world service, applied at a server tick,
//! and logged; clients never send positions or outcomes. Connecting marks the
//! player present, which is what lets a clash open as a live battle.

use std::time::Duration;

use axum::{
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::IntoResponse,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;
use tol_core::realtime::{Action, Side};
use tol_model::{PlayerId, UnitKind};
use uuid::Uuid;

use crate::{auth::AuthUser, state::AppState};

#[derive(Debug, Deserialize, Serialize)]
struct ClientOrder {
    squad: UnitKind,
    action: Action,
}

pub async fn battle_socket(
    upgrade: WebSocketUpgrade,
    State(state): State<AppState>,
    user: AuthUser,
) -> impl IntoResponse {
    upgrade.on_upgrade(move |socket| run(socket, state, user.player_id))
}

async fn send(socket: &mut WebSocket, value: serde_json::Value) -> bool {
    socket
        .send(Message::Text(value.to_string().into()))
        .await
        .is_ok()
}

async fn run(mut socket: WebSocket, state: AppState, player: PlayerId) {
    let _present = state.world.presence(player);
    let mut feed: Option<(
        Uuid,
        Side,
        tokio::sync::broadcast::Receiver<tol_core::realtime::Snapshot>,
    )> = None;
    let mut poll = tokio::time::interval(Duration::from_millis(500));
    if !send(&mut socket, json!({ "type": "waiting" })).await {
        return;
    }

    loop {
        tokio::select! {
            _ = poll.tick(), if feed.is_none() => {
                if let Some(view) = state.world.live_battle_of(player)
                    && let Some(receiver) = state.world.subscribe_live(view.battle_id)
                {
                    let opened = json!({
                        "type": "battle",
                        "battle_id": view.battle_id,
                        "side": view.side,
                        "snapshot": state.world.live_snapshot(view.battle_id),
                    });
                    if !send(&mut socket, opened).await {
                        return;
                    }
                    feed = Some((view.battle_id, view.side, receiver));
                }
            }
            update = async {
                match feed.as_mut() {
                    Some((_, _, receiver)) => receiver.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                match update {
                    Ok(snapshot) => {
                        let finished = snapshot.finished;
                        let id = feed.as_ref().map(|(id, ..)| *id);
                        if !send(&mut socket, json!({ "type": "snapshot", "battle_id": id, "snapshot": snapshot })).await {
                            return;
                        }
                        if finished {
                            if !send(&mut socket, json!({ "type": "finished", "battle_id": id })).await {
                                return;
                            }
                            feed = None;
                        }
                    }
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => feed = None,
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let reply = match (serde_json::from_str::<ClientOrder>(&text), feed.as_ref()) {
                            (Ok(order), Some((id, ..))) => state
                                .world
                                .submit_live_command(player, *id, order.squad, order.action)
                                .err()
                                .map(|error| json!({ "type": "error", "message": error.to_string() })),
                            (Ok(_), None) => Some(json!({ "type": "error", "message": "you are not in a battle" })),
                            (Err(_), _) => Some(json!({ "type": "error", "message": "unreadable order" })),
                        };
                        if let Some(reply) = reply && !send(&mut socket, reply).await {
                            return;
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            return;
                        }
                    }
                    Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}
