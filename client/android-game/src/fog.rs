//! Fog of war: land you have not explored stays under clouds, on the map and on the minimap; exploring parts them.
//!
//! What counts as explored is kept per 4x4-tile chunk (the map's own chunk), revealed by where you have been or
//! built: around the capital, around every tile you own, around your builders and armies as they move, and around
//! other players' land, towns and buildings that your sight shows. It is remembered between sessions (a small
//! file in the data directory) and never forgotten.

use std::collections::HashSet;

use bevy::prelude::*;
use tol_core::{hex, worldgen};
use tol_model::AxialCoord;

use crate::{
    api::{self, Session},
    art::{GROUND_Y, HEX_SIZE},
    bake::{self, Bake},
    workers::{Crew, Task},
    world::WorldMap,
};

/// Tiles revealed around the capital from the start, around owned land, builders and armies.
const HOME_REVEAL: i32 = 8;
const LAND_REVEAL: i32 = 2;
const CREW_REVEAL: i32 = 5;
const ARMY_REVEAL: i32 = 4;
/// Other players' land, towns and buildings: just the thing itself and what touches it.
const RIVAL_REVEAL: i32 = 1;

#[derive(Resource, Default)]
pub struct Explored {
    chunks: HashSet<(i32, i32)>,
    /// Bumped whenever something new is explored (the minimap repaints on it).
    pub rev: u64,
    loaded_for: Option<uuid::Uuid>,
    unsaved: bool,
}

impl Explored {
    /// Whether anything is known yet (before the player's first reveal there is nothing to cloud).
    #[must_use]
    pub fn known(&self) -> bool {
        !self.chunks.is_empty() && std::env::var_os("TOL_FOG_OFF").is_none()
    }

    #[must_use]
    pub fn chunk(&self, chunk: (i32, i32)) -> bool {
        self.chunks.contains(&chunk)
    }

    #[must_use]
    pub fn tile(&self, q: i32, r: i32) -> bool {
        self.chunks.contains(&bake::chunk_of(q, r))
    }

    /// Explore every chunk that touches the hexes within `radius` of `(q, r)`.
    fn reveal(&mut self, q: i32, r: i32, radius: i32) {
        let (c0, c1) = (
            bake::chunk_of(q - radius, r - radius),
            bake::chunk_of(q + radius, r + radius),
        );
        for cq in c0.0..=c1.0 {
            for cr in c0.1..=c1.1 {
                if self.chunks.insert((cq, cr)) {
                    self.rev += 1;
                    self.unsaved = true;
                }
            }
        }
    }
}

pub struct FogPlugin;

impl Plugin for FogPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Explored>().add_systems(
            Update,
            (explore, cover_unexplored)
                .chain()
                .run_if(resource_exists::<WorldMap>),
        );
    }
}

fn path_for(player: uuid::Uuid) -> std::path::PathBuf {
    api::data_dir().join(format!(
        "explored-{}.json",
        &player.simple().to_string()[..12]
    ))
}

/// Reveal what the player's presence reaches, and keep the file up to date.
fn explore(
    time: Res<Time>,
    session: Res<Session>,
    crew: Res<Crew>,
    mut explored: ResMut<Explored>,
    mut clock: Local<(f32, f32)>,
) {
    clock.0 += time.delta_secs();
    if clock.0 < 0.4 {
        return;
    }
    clock.0 = 0.0;
    let s = &session.state;
    let (Some(player), Some((hq, hr))) = (s.player_id, s.home) else {
        return;
    };
    if explored.loaded_for != Some(player) {
        explored.loaded_for = Some(player);
        if std::env::var_os("TOL_FOG_OFF").is_none()
            && let Some(list) = std::fs::read(path_for(player))
                .ok()
                .and_then(|b| serde_json::from_slice::<Vec<[i32; 2]>>(&b).ok())
        {
            explored
                .chunks
                .extend(list.into_iter().map(|c| (c[0], c[1])));
            explored.rev += 1;
        }
    }
    explored.reveal(hq, hr, HOME_REVEAL);
    for &(q, r) in &s.territory {
        explored.reveal(q, r, LAND_REVEAL);
    }
    for m in crew
        .members
        .iter()
        .filter(|m| !matches!(m.task, Task::Inside))
    {
        let at = hex::pixel_to_hex(m.pos.x, m.pos.y / GROUND_Y, HEX_SIZE);
        explored.reveal(at.q, at.r, CREW_REVEAL);
    }
    for a in &s.armies {
        explored.reveal(a.q, a.r, ARMY_REVEAL);
    }
    for t in s.foreign_tiles() {
        explored.reveal(t.q, t.r, RIVAL_REVEAL);
    }
    if let Some(v) = &s.vision {
        for b in &v.buildings {
            explored.reveal(b.q, b.r, RIVAL_REVEAL);
        }
        for t in &v.settlements {
            explored.reveal(t.q, t.r, LAND_REVEAL);
        }
    }
    // save a few seconds after the last discovery
    clock.1 += 0.4;
    if explored.unsaved && clock.1 >= 4.0 {
        clock.1 = 0.0;
        explored.unsaved = false;
        let list: Vec<[i32; 2]> = explored.chunks.iter().map(|c| [c.0, c.1]).collect();
        if let Ok(bytes) = serde_json::to_vec(&list) {
            let _ = std::fs::write(path_for(player), bytes);
        }
    }
}

/// What `cover_unexplored` keeps between frames.
#[derive(Default)]
struct Covers {
    /// The clouds over each unexplored loaded chunk.
    clouds: std::collections::HashMap<(i32, i32), Vec<Entity>>,
    /// Chunks wholly outside the world (they already have permanent mist).
    outside: HashSet<(i32, i32)>,
    clock: f32,
}

/// Clouds over every loaded chunk that is not explored; when it is, they part.
fn cover_unexplored(
    mut commands: Commands,
    time: Res<Time>,
    explored: Res<Explored>,
    world: Res<WorldMap>,
    bake: Res<Bake>,
    mut covers: Local<Covers>,
) {
    if std::env::var_os("TOL_FOG_OFF").is_some() || !bake.ready() {
        return;
    }
    covers.clock += time.delta_secs();
    if covers.clock < 0.2 {
        return;
    }
    covers.clock = 0.0;
    let covers = &mut *covers;
    // the fog goes with its chunk when the map scrolls away
    covers
        .clouds
        .retain(|chunk, _| world.spawned.contains(chunk));
    // nothing is known about the player yet: no fog decisions
    if !explored.known() {
        return;
    }
    for chunk in &world.spawned {
        if explored.chunk(*chunk)
            || covers.clouds.contains_key(chunk)
            || covers.outside.contains(chunk)
        {
            continue;
        }
        // chunks wholly outside the world already have permanent mist
        let inside = bake::chunk_tiles(*chunk)
            .any(|(q, r)| worldgen::generate_tile(&world.config, AxialCoord::new(q, r)).is_some());
        if !inside {
            covers.outside.insert(*chunk);
            continue;
        }
        covers
            .clouds
            .insert(*chunk, bake::spawn_fog(&mut commands, &bake, *chunk));
    }
    covers.clouds.retain(|chunk, ids| {
        if !explored.chunk(*chunk) {
            return true;
        }
        for id in ids.iter() {
            commands.entity(*id).try_insert(bake::Parting);
        }
        false
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revealing_marks_the_chunks_a_disc_touches() {
        let mut e = Explored::default();
        assert!(!e.known());
        e.reveal(10, 10, 0);
        assert!(e.known());
        assert!(e.tile(10, 10));
        assert!(e.chunk(bake::chunk_of(10, 10)));
        assert!(!e.tile(30, 30));
        let before = e.rev;
        e.reveal(10, 10, 0); // nothing new
        assert_eq!(e.rev, before);
        // a disc that crosses a chunk border reveals both sides
        e.reveal(8, 8, 2);
        assert!(e.tile(6, 6) && e.tile(10, 10));
    }
}
