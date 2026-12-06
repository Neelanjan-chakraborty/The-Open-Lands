//! WebSocket transport for real-time battles.
//!
//! The socket is only a pipe for the transport-neutral messages in
//! `tol_protocol::completion` (`LiveServerMessage` out, `LiveClientMessage`
//! in). Every order is validated and rate limited by the world service,
//! applied at a server tick, and logged; clients never send positions or
//! outcomes. Connecting marks the player present, which is what lets a clash
//! open as a live battle. A reconnecting client is simply sent the battle and
//! its current snapshot again, so recovery needs no special protocol.

use std::time::Duration;

use axum::{
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::IntoResponse,
};
use tokio::sync::broadcast::{Receiver, error::RecvError};
use tol_core::realtime::{Side, Snapshot};
use tol_model::PlayerId;
use tol_protocol::{LiveClientMessage, LiveServerMessage};
use uuid::Uuid;

use crate::{auth::AuthUser, state::AppState};

pub async fn battle_socket(
    upgrade: WebSocketUpgrade,
    State(state): State<AppState>,
    user: AuthUser,
) -> impl IntoResponse {
    upgrade.on_upgrade(move |socket| run(socket, state, user.player_id))
}

async fn send(socket: &mut WebSocket, message: &LiveServerMessage) -> bool {
    match serde_json::to_string(message) {
        Ok(text) => socket.send(Message::Text(text.into())).await.is_ok(),
        Err(_) => false,
    }
}

fn error(message: impl Into<String>) -> LiveServerMessage {
    LiveServerMessage::Error {
        message: message.into(),
    }
}

async fn run(mut socket: WebSocket, state: AppState, player: PlayerId) {
    let _present = state.world.presence(player);
    let mut feed: Option<(Uuid, Side, Receiver<Snapshot>)> = None;
    let mut poll = tokio::time::interval(Duration::from_millis(250));
    if !send(&mut socket, &LiveServerMessage::Waiting).await {
        return;
    }

    loop {
        tokio::select! {
            _ = poll.tick(), if feed.is_none() => {
                if let Some(view) = state.world.live_battle_of(player)
                    && let Some(receiver) = state.world.subscribe_live(view.battle_id)
                {
                    let opened = LiveServerMessage::Battle {
                        battle_id: view.battle_id,
                        side: view.side,
                        snapshot: state.world.live_snapshot(view.battle_id),
                    };
                    if !send(&mut socket, &opened).await {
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
                        if !send(&mut socket, &LiveServerMessage::Snapshot { battle_id: id, snapshot }).await {
                            return;
                        }
                        if finished {
                            if !send(&mut socket, &LiveServerMessage::Finished { battle_id: id }).await {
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
                        let reply = match (serde_json::from_str::<LiveClientMessage>(&text), feed.as_ref()) {
                            (Ok(order), Some((id, ..))) => state
                                .world
                                .submit_live_command(player, *id, order.squad, order.action)
                                .err()
                                .map(|failure| error(failure.to_string())),
                            (Ok(_), None) => Some(error("you are not in a battle")),
                            (Err(_), _) => Some(error("unreadable order")),
                        };
                        if let Some(reply) = reply && !send(&mut socket, &reply).await {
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
