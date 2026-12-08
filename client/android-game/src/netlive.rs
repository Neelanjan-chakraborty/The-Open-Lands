//! The world connection: one WebSocket to the server (`/api/v1/live/world`) on its own thread.
//!
//! Up goes my builders' positions (only when they change, plus a keepalive); down come the other players' builders
//! (whole, whenever anything changed) and a hint when the world changed, which wakes the API thread so it reads what
//! is around me again at once. Frames are the small binary ones in `tol_protocol::presence`. Plain `ws://` only, like
//! the HTTP client (no TLS here). A dropped connection is retried every couple of seconds; nothing else depends on it.

use std::{
    io::ErrorKind,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use tol_protocol::presence::{
    CrewMarkDto, FRAME_DIRTY, FRAME_PRESENCE, RemoteCrewDto, decode_snapshot, encode_client,
};
use tungstenite::{Message, client::IntoClientRequest, stream::MaybeTlsStream};

use crate::api::Command;

/// What the game thread and the connection thread share.
#[derive(Default)]
pub struct LiveShared {
    /// The access token (written by the API thread after sign-in).
    pub token: Option<String>,
    /// My builders, and a counter that moves when they change.
    pub out: Vec<CrewMarkDto>,
    pub out_seq: u64,
    /// Everybody else's builders, and a counter that moves with each snapshot.
    pub others: Vec<RemoteCrewDto>,
    pub others_seq: u64,
}

/// A keepalive goes up this often even if nothing changed (the server drops a player that goes quiet).
const KEEPALIVE: Duration = Duration::from_secs(2);
/// How long a read waits before the loop looks for something to send.
const READ_WAIT: Duration = Duration::from_millis(40);

pub fn spawn(base: String, shared: Arc<Mutex<LiveShared>>, wake: mpsc::Sender<Command>) {
    let _ = thread::Builder::new()
        .name("tol-live".into())
        .spawn(move || {
            loop {
                let token = shared.lock().ok().and_then(|s| s.token.clone());
                match token {
                    Some(token) => {
                        let _ = serve(&base, &token, &shared, &wake);
                        // the others are unknown while disconnected
                        if let Ok(mut s) = shared.lock() {
                            s.others.clear();
                            s.others_seq += 1;
                        }
                        thread::sleep(Duration::from_secs(2));
                    }
                    None => thread::sleep(Duration::from_millis(500)),
                }
            }
        });
}

fn serve(
    base: &str,
    token: &str,
    shared: &Arc<Mutex<LiveShared>>,
    wake: &mpsc::Sender<Command>,
) -> Result<(), Box<dyn std::error::Error>> {
    let url = format!(
        "{}/api/v1/live/world",
        base.trim_end_matches('/').replacen("http", "ws", 1)
    );
    let mut request = url.into_client_request()?;
    request
        .headers_mut()
        .insert("Authorization", format!("Bearer {token}").parse()?);
    let (mut socket, _) = tungstenite::connect(request)?;
    if let MaybeTlsStream::Plain(stream) = socket.get_mut() {
        stream.set_read_timeout(Some(READ_WAIT))?;
        stream.set_nodelay(true)?;
    }
    let mut sent_seq = u64::MAX;
    let mut last_send = Instant::now() - KEEPALIVE;
    loop {
        let (marks, seq) = {
            let s = shared.lock().map_err(|_| "poisoned")?;
            (
                if s.out_seq == sent_seq && last_send.elapsed() < KEEPALIVE {
                    None
                } else {
                    Some(s.out.clone())
                },
                s.out_seq,
            )
        };
        if let Some(marks) = marks {
            socket.send(Message::binary(encode_client(&marks)))?;
            sent_seq = seq;
            last_send = Instant::now();
        }
        match socket.read() {
            Ok(Message::Binary(frame)) => match frame.first() {
                Some(&FRAME_PRESENCE) => {
                    if let Some(others) = decode_snapshot(&frame) {
                        let mut s = shared.lock().map_err(|_| "poisoned")?;
                        s.others = others;
                        s.others_seq += 1;
                    }
                }
                Some(&FRAME_DIRTY) => {
                    let _ = wake.send(Command::Pulse);
                }
                _ => {}
            },
            Ok(Message::Close(_)) => return Ok(()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => return Err(e.into()),
        }
    }
}
