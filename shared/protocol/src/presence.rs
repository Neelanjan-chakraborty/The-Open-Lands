//! Live presence: where a player's builders are and what they are doing, so other players see them move.
//! Not persisted anywhere; the server keeps the last report of each player in memory while they are connected.
//!
//! It travels over the world WebSocket as small binary frames (a builder is 12 bytes), not JSON:
//!
//! * client → server `[FRAME_PRESENCE][n][n × mark]`: my builders (sent when they change, and every 2 s as a keepalive);
//! * server → client `[FRAME_PRESENCE][players][players × (uuid[16] n n × mark)]`: everybody else's, whole, whenever
//!   anything changed;
//! * server → client `[FRAME_DIRTY]`: something in the world changed (a tree was cut, a building went up ...), read
//!   what is around you again.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const FRAME_PRESENCE: u8 = 1;
pub const FRAME_DIRTY: u8 = 2;

/// Bytes of one encoded [`CrewMarkDto`].
pub const MARK_BYTES: usize = 12;
/// Most builders one player reports.
pub const MAX_CREW: usize = 16;

/// One builder.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CrewMarkDto {
    pub id: u16,
    /// World position (the client's map units).
    pub x: f32,
    pub y: f32,
    /// Index into [`ACTIONS`].
    pub action: u8,
    /// Facing away from the camera (back view).
    pub back: bool,
    /// Mirrored sprite.
    pub flip: bool,
    /// What the builder carries: 0 nothing, 1 food, 2 wood, 3 stone, 4 gold.
    pub carry: u8,
}

/// The sprite clips a builder can be showing.
pub const ACTIONS: [&str; 6] = ["idle", "walk", "woodcutting", "mining", "food", "building"];

#[derive(Debug, Clone, PartialEq)]
pub struct RemoteCrewDto {
    pub player_id: Uuid,
    pub crew: Vec<CrewMarkDto>,
}

fn put_marks(out: &mut Vec<u8>, marks: &[CrewMarkDto]) {
    let marks = &marks[..marks.len().min(MAX_CREW)];
    out.push(marks.len() as u8);
    for m in marks {
        out.extend_from_slice(&m.id.to_le_bytes());
        out.extend_from_slice(&m.x.to_le_bytes());
        out.extend_from_slice(&m.y.to_le_bytes());
        out.push(m.action);
        out.push(u8::from(m.back) | u8::from(m.flip) << 1 | (m.carry & 7) << 2);
    }
}

/// Read `[n][n × mark]` at the start of `buf`: the marks and the bytes used.
fn take_marks(buf: &[u8]) -> Option<(Vec<CrewMarkDto>, usize)> {
    let n = usize::from(*buf.first()?);
    if n > MAX_CREW || buf.len() < 1 + n * MARK_BYTES {
        return None;
    }
    let f32_at = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let marks = buf[1..1 + n * MARK_BYTES]
        .chunks_exact(MARK_BYTES)
        .map(|c| CrewMarkDto {
            id: u16::from_le_bytes([c[0], c[1]]),
            x: f32_at(&c[2..6]),
            y: f32_at(&c[6..10]),
            action: c[10],
            back: c[11] & 1 != 0,
            flip: c[11] & 2 != 0,
            carry: (c[11] >> 2) & 7,
        })
        .collect();
    Some((marks, 1 + n * MARK_BYTES))
}

#[must_use]
pub fn encode_client(marks: &[CrewMarkDto]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + marks.len() * MARK_BYTES);
    out.push(FRAME_PRESENCE);
    put_marks(&mut out, marks);
    out
}

/// My builders, from a client frame. `None` for anything that is not a well-formed presence frame.
#[must_use]
pub fn decode_client(frame: &[u8]) -> Option<Vec<CrewMarkDto>> {
    match frame.split_first()? {
        (&FRAME_PRESENCE, rest) => take_marks(rest).map(|(marks, _)| marks),
        _ => None,
    }
}

#[must_use]
pub fn encode_snapshot(others: &[RemoteCrewDto]) -> Vec<u8> {
    let others = &others[..others.len().min(usize::from(u8::MAX))];
    let mut out = vec![FRAME_PRESENCE, others.len() as u8];
    for other in others {
        out.extend_from_slice(other.player_id.as_bytes());
        put_marks(&mut out, &other.crew);
    }
    out
}

#[must_use]
pub fn decode_snapshot(frame: &[u8]) -> Option<Vec<RemoteCrewDto>> {
    let (&kind, rest) = frame.split_first()?;
    if kind != FRAME_PRESENCE {
        return None;
    }
    let (&players, mut rest) = rest.split_first()?;
    let mut out = Vec::with_capacity(usize::from(players));
    for _ in 0..players {
        let id: [u8; 16] = rest.get(..16)?.try_into().ok()?;
        let (crew, used) = take_marks(&rest[16..])?;
        out.push(RemoteCrewDto {
            player_id: Uuid::from_bytes(id),
            crew,
        });
        rest = &rest[16 + used..];
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(id: u16) -> CrewMarkDto {
        CrewMarkDto {
            id,
            x: 12.5 + f32::from(id),
            y: -3.25,
            action: 3,
            back: id.is_multiple_of(2),
            flip: true,
            carry: 4,
        }
    }

    #[test]
    fn client_frames_round_trip() {
        let marks: Vec<_> = (0..5).map(mark).collect();
        let frame = encode_client(&marks);
        assert_eq!(frame.len(), 2 + 5 * MARK_BYTES);
        assert_eq!(decode_client(&frame), Some(marks));
        assert_eq!(decode_client(&encode_client(&[])), Some(Vec::new()));
    }

    #[test]
    fn snapshots_round_trip() {
        let others = vec![
            RemoteCrewDto {
                player_id: Uuid::new_v4(),
                crew: vec![mark(1), mark(2)],
            },
            RemoteCrewDto {
                player_id: Uuid::new_v4(),
                crew: Vec::new(),
            },
        ];
        assert_eq!(decode_snapshot(&encode_snapshot(&others)), Some(others));
    }

    #[test]
    fn garbage_is_refused_not_trusted() {
        assert_eq!(decode_client(&[]), None);
        assert_eq!(decode_client(&[FRAME_DIRTY]), None);
        // claims 3 builders, carries none
        assert_eq!(decode_client(&[FRAME_PRESENCE, 3]), None);
        // claims more than the cap
        assert_eq!(decode_client(&[FRAME_PRESENCE, 200]), None);
        assert_eq!(decode_snapshot(&[FRAME_PRESENCE, 1, 0, 0]), None);
    }
}
