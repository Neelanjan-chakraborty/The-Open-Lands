//! Construction workers (visual only; the server tracks the build, not the builder).
//!
//! Every building under construction gets a worker. They leave from where they were last working (the nearest
//! farm, lumberyard, quarry or market, else the town hall), walk to the site, hammer away with puffs of dust until
//! the server finishes the build, then walk back to that work (or the town hall) and are gone.

use std::collections::HashSet;

use bevy::prelude::*;
use tol_model::{BuildingKind, QueueKind};

use crate::{
    api::Session,
    art::{self, Art, HEX_SIZE, Paused},
    world::{Blockers, tile_pos},
};

/// World units per second.
const SPEED: f32 = 38.0;
/// Seconds between hammer blows.
const BLOW_SECS: f32 = 0.7;
const ARRIVE: f32 = 1.5;

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    ToSite,
    Working,
    Returning,
}

#[derive(Component)]
struct Worker {
    item: String,
    site: Vec2,
    home: Vec2,
    pos: Vec2,
    phase: Phase,
    clock: f32,
}

/// A puff of dust at the building site.
#[derive(Component)]
struct Dust {
    age: f32,
}

pub struct WorkersPlugin;

impl Plugin for WorkersPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, (sync_workers, move_workers, fade_dust).chain());
    }
}

/// Where the worker last worked: the nearest working building to `site`, else the town hall.
fn home_for(site: Vec2, session: &Session) -> Vec2 {
    let s = &session.state;
    let town_hall = s.home.map_or(site, tile_pos);
    let Some(e) = &s.economy else {
        return town_hall;
    };
    e.buildings
        .iter()
        .filter(|b| {
            matches!(
                b.kind,
                BuildingKind::Farm
                    | BuildingKind::Lumberyard
                    | BuildingKind::Quarry
                    | BuildingKind::Market
            )
        })
        .map(|b| tile_pos((b.q, b.r)))
        .min_by(|a, b| a.distance(site).total_cmp(&b.distance(site)))
        .unwrap_or(town_hall)
}

/// The spot beside a site where the worker stands: not on the building, and clear of props if possible.
fn stand_point(tile: (i32, i32), blockers: &Blockers) -> Vec2 {
    let site = tile_pos(tile);
    let spots = [
        Vec2::new(0.85, -0.55),
        Vec2::new(-0.85, -0.55),
        Vec2::new(0.0, -0.95),
        Vec2::new(0.95, 0.1),
        Vec2::new(-0.95, 0.1),
    ]
    .map(|o| site + o * HEX_SIZE);
    spots
        .into_iter()
        .find(|p| !blockers.hits(tile, *p, art::UNIT_RADIUS))
        .unwrap_or(spots[0])
}

fn sync_workers(
    mut commands: Commands,
    art: Option<Res<Art>>,
    session: Res<Session>,
    blockers: Res<Blockers>,
    mut workers: Query<&mut Worker>,
    mut seen: Local<u64>,
) {
    let Some(art) = art else {
        return;
    };
    let Some(economy) = &session.state.economy else {
        return;
    };
    if *seen == session.state.revision && !workers.is_empty() {
        return;
    }
    *seen = session.state.revision;
    let mut active = HashSet::new();
    for item in &economy.queue {
        let (QueueKind::Build, Some(q), Some(r)) = (item.kind, item.q, item.r) else {
            continue;
        };
        let id = item.id.to_string();
        active.insert(id.clone());
        if workers.iter().any(|w| w.item == id) {
            continue;
        }
        let site = stand_point((q, r), &blockers);
        let home = home_for(tile_pos((q, r)), &session);
        let Some(entity) = art::spawn_unit(&mut commands, &art, "worker", "walk", "front", home)
        else {
            continue;
        };
        commands.entity(entity).insert(Worker {
            item: id,
            site,
            home,
            pos: home,
            phase: Phase::ToSite,
            clock: 0.0,
        });
    }
    // The build finished (or was cancelled): walk back to the previous work.
    for mut w in &mut workers {
        if w.phase != Phase::Returning && !active.contains(&w.item) {
            w.phase = Phase::Returning;
        }
    }
}

fn move_workers(
    mut commands: Commands,
    time: Res<Time>,
    mut workers: Query<(Entity, &mut Worker, &mut Transform, &mut Sprite)>,
) {
    let dt = time.delta_secs();
    for (entity, mut w, mut transform, mut sprite) in &mut workers {
        w.clock += dt;
        let target = match w.phase {
            Phase::ToSite | Phase::Working => w.site,
            Phase::Returning => w.home,
        };
        let mut bob = Vec2::ZERO;
        let mut squash = 1.0;
        if w.phase == Phase::Working {
            // Hammering: a quick dip on each blow, with dust beside the building.
            let t = (w.clock % BLOW_SECS) / BLOW_SECS;
            let hit = (1.0 - (t * 6.0).min(1.0)).max(0.0);
            bob.y = -1.2 * hit;
            squash = 1.0 - 0.08 * hit;
            if t < dt / BLOW_SECS + 0.0001 {
                spawn_dust(
                    &mut commands,
                    w.site + Vec2::new(-HEX_SIZE * 0.5, HEX_SIZE * 0.3),
                );
            }
            commands.entity(entity).try_remove::<Paused>();
        } else {
            let to = target - w.pos;
            let step = SPEED * dt;
            if to.length() <= step.max(ARRIVE) {
                w.pos = target;
                match w.phase {
                    Phase::ToSite => {
                        w.phase = Phase::Working;
                        w.clock = 0.0;
                    }
                    Phase::Returning => {
                        commands.entity(entity).try_despawn();
                        continue;
                    }
                    Phase::Working => {}
                }
            } else {
                w.pos += to.normalize() * step;
                sprite.flip_x = to.x < 0.0;
            }
            commands.entity(entity).try_remove::<Paused>();
        }
        transform.translation = Vec3::new(w.pos.x + bob.x, w.pos.y + bob.y, art::depth(w.pos.y));
        transform.scale = Vec3::new(1.0, squash, 1.0);
    }
}

fn spawn_dust(commands: &mut Commands, at: Vec2) {
    for k in 0..3 {
        let off = Vec2::new(k as f32 * 3.0 - 3.0, k as f32 * 1.5);
        let mut sprite = Sprite::from_color(
            Color::srgba(0.86, 0.80, 0.68, 0.45),
            Vec2::splat(2.5 + k as f32),
        );
        sprite.color = Color::srgba(0.86, 0.80, 0.68, 0.55);
        commands.spawn((
            sprite,
            Transform::from_xyz(at.x + off.x, at.y + off.y, art::depth(at.y) + 0.001),
            Dust {
                age: -(k as f32) * 0.05,
            },
        ));
    }
}

fn fade_dust(
    mut commands: Commands,
    time: Res<Time>,
    mut dust: Query<(Entity, &mut Dust, &mut Transform, &mut Sprite)>,
) {
    for (entity, mut d, mut t, mut sprite) in &mut dust {
        d.age += time.delta_secs();
        if d.age < 0.0 {
            continue;
        }
        let life = d.age / 0.9;
        if life >= 1.0 {
            commands.entity(entity).try_despawn();
            continue;
        }
        t.translation.y += 9.0 * time.delta_secs();
        t.scale = Vec3::splat(1.0 + life * 1.6);
        sprite.color = sprite.color.with_alpha(0.45 * (1.0 - life));
    }
}
