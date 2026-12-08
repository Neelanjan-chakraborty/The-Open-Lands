//! The live hub: the builders every connected player last reported, and a "the world changed" hint.
//! Nothing here is persisted. A report is replaced by the next one; a player who disconnects (or goes quiet for
//! [`STALE`]) disappears. Everything is behind one short-lived mutex, and the version counter lets each socket skip
//! work (and traffic) when nothing changed.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use tokio::sync::broadcast;
use tol_protocol::presence::{CrewMarkDto, MAX_CREW, RemoteCrewDto};
use uuid::Uuid;

/// A player that has not reported for this long is dropped (clients repeat themselves every 2 s).
const STALE: Duration = Duration::from_secs(8);

/// When a player last reported, and the builders they reported.
type Report = (Instant, Vec<CrewMarkDto>);

struct Inner {
    crews: Mutex<HashMap<Uuid, Report>>,
    /// Players with a world socket open (a count, so a quick reconnect does not flicker).
    online: Mutex<HashMap<Uuid, u32>>,
    /// Bumped whenever the set of builders changes.
    version: AtomicU64,
    dirty: broadcast::Sender<()>,
}

#[derive(Clone)]
pub struct Presence {
    inner: Arc<Inner>,
}

impl Default for Presence {
    fn default() -> Self {
        Self {
            inner: Arc::new(Inner {
                crews: Mutex::new(HashMap::new()),
                online: Mutex::new(HashMap::new()),
                version: AtomicU64::new(0),
                dirty: broadcast::channel(16).0,
            }),
        }
    }
}

impl Presence {
    /// Record `player`'s builders. Only a real change bumps the version.
    pub fn report(&self, player: Uuid, mut crew: Vec<CrewMarkDto>) {
        crew.truncate(MAX_CREW);
        let Ok(mut map) = self.inner.crews.lock() else {
            return;
        };
        let changed = match map.get(&player) {
            Some((_, old)) => *old != crew,
            None => !crew.is_empty(),
        };
        if crew.is_empty() {
            map.remove(&player);
        } else {
            map.insert(player, (Instant::now(), crew));
        }
        if changed {
            self.inner.version.fetch_add(1, Ordering::Release);
        }
    }

    /// A world socket opened for `player`.
    pub fn connect(&self, player: Uuid) {
        if let Ok(mut online) = self.inner.online.lock() {
            *online.entry(player).or_default() += 1;
        }
    }

    /// A world socket closed: the player is gone from the map, and offline once their last socket is.
    pub fn disconnect(&self, player: Uuid) {
        if let Ok(mut online) = self.inner.online.lock()
            && let Some(count) = online.get_mut(&player)
        {
            *count -= 1;
            if *count == 0 {
                online.remove(&player);
            }
        }
        self.remove(player);
    }

    #[must_use]
    pub fn is_online(&self, player: Uuid) -> bool {
        self.inner
            .online
            .lock()
            .is_ok_and(|online| online.contains_key(&player))
    }

    pub fn remove(&self, player: Uuid) {
        if let Ok(mut map) = self.inner.crews.lock()
            && map.remove(&player).is_some()
        {
            self.inner.version.fetch_add(1, Ordering::Release);
        }
    }

    /// Drop players that went quiet.
    pub fn reap(&self) {
        let now = Instant::now();
        if let Ok(mut map) = self.inner.crews.lock() {
            let before = map.len();
            map.retain(|_, (at, _)| now.duration_since(*at) < STALE);
            if map.len() != before {
                self.inner.version.fetch_add(1, Ordering::Release);
            }
        }
    }

    #[must_use]
    pub fn version(&self) -> u64 {
        self.inner.version.load(Ordering::Acquire)
    }

    /// Everybody's builders but `player`'s own.
    #[must_use]
    pub fn others(&self, player: Uuid) -> Vec<RemoteCrewDto> {
        let Ok(map) = self.inner.crews.lock() else {
            return Vec::new();
        };
        map.iter()
            .filter(|(id, _)| **id != player)
            .map(|(id, (_, crew))| RemoteCrewDto {
                player_id: *id,
                crew: crew.clone(),
            })
            .collect()
    }

    /// Tell every connected client that something in the world changed (they read what is around them again).
    pub fn mark_dirty(&self) {
        let _ = self.inner.dirty.send(());
    }

    #[must_use]
    pub fn subscribe_dirty(&self) -> broadcast::Receiver<()> {
        self.inner.dirty.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(id: u16) -> CrewMarkDto {
        CrewMarkDto {
            id,
            x: 1.0,
            y: 2.0,
            action: 0,
            back: false,
            flip: false,
            carry: 0,
        }
    }

    #[test]
    fn players_see_each_other_but_not_themselves() {
        let hub = Presence::default();
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        hub.report(a, vec![mark(1)]);
        hub.report(b, vec![mark(7), mark(8)]);
        let seen_by_b = hub.others(b);
        assert_eq!(seen_by_b.len(), 1);
        assert_eq!(seen_by_b[0].player_id, a);
        assert_eq!(hub.others(a)[0].crew.len(), 2);
        // reporting nobody (or leaving) takes a player off the map
        hub.report(b, Vec::new());
        assert!(hub.others(a).is_empty());
    }

    #[test]
    fn the_version_only_moves_on_a_real_change() {
        let hub = Presence::default();
        let a = Uuid::new_v4();
        hub.report(a, vec![mark(1)]);
        let v = hub.version();
        hub.report(a, vec![mark(1)]); // a keepalive
        assert_eq!(hub.version(), v);
        hub.report(a, vec![mark(2)]);
        assert_eq!(hub.version(), v + 1);
        hub.remove(a);
        assert_eq!(hub.version(), v + 2);
        hub.remove(a);
        assert_eq!(hub.version(), v + 2);
    }

    #[test]
    fn a_player_reports_at_most_the_cap() {
        let hub = Presence::default();
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        hub.report(a, (0..100).map(mark).collect());
        assert_eq!(hub.others(b)[0].crew.len(), MAX_CREW);
    }
}
