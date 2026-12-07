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
    art::{self, Art, HEX_SIZE},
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

/// A construction worker. The entity is just a position; its look (the walking or building clip) is a child that is
/// swapped when the action changes.
#[derive(Component)]
struct Worker {
    item: String,
    site: Vec2,
    home: Vec2,
    pos: Vec2,
    phase: Phase,
    clock: f32,
    /// What is attached now: (action, facing, mirrored).
    look: (&'static str, &'static str, bool),
}

/// A short-lived worker shown gathering a prop you just harvested (woodcutting, foraging or mining).
#[derive(Component)]
struct Gatherer {
    left: f32,
}

/// A puff of dust at the building site.
#[derive(Component)]
struct Dust {
    age: f32,
}

pub struct WorkersPlugin;

impl Plugin for WorkersPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            (sync_workers, move_workers, harvest_effects, fade_dust).chain(),
        );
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
        let look = ("walk", "front", false);
        let root = commands
            .spawn((
                Transform::from_xyz(home.x, home.y, art::depth(home.y)),
                Visibility::default(),
                Worker {
                    item: id,
                    site,
                    home,
                    pos: home,
                    phase: Phase::ToSite,
                    clock: 0.0,
                    look,
                },
            ))
            .id();
        art::attach_worker(
            &mut commands,
            &art,
            root,
            look.0,
            look.1,
            art::team_colour(1),
            look.2,
            false,
        );
    }
    // The build finished (or was cancelled): walk back to the previous work.
    for mut w in &mut workers {
        if w.phase != Phase::Returning && !active.contains(&w.item) {
            w.phase = Phase::Returning;
        }
    }
}

/// The clip to show for what the worker is doing: walking towards or away from the viewer (mirrored for the
/// left), or hammering at the site.
fn look_for(art: &Art, w: &Worker, to: Vec2) -> (&'static str, &'static str, bool) {
    if w.phase == Phase::Working && art.has_worker("building", "front") {
        return ("building", "front", false);
    }
    let facing = if to.y > 0.0 && art.has_worker("walk", "back") {
        "back"
    } else {
        "front"
    };
    let action = if art.has_worker("walk", facing) {
        "walk"
    } else {
        "idle"
    };
    (
        action,
        if art.has_worker(action, facing) {
            facing
        } else {
            "front"
        },
        to.x < 0.0,
    )
}

fn move_workers(
    mut commands: Commands,
    art: Option<Res<Art>>,
    time: Res<Time>,
    mut workers: Query<(Entity, &mut Worker, &mut Transform, Option<&Children>)>,
    visuals: Query<Entity, With<art::WorkerVisual>>,
) {
    let Some(art) = art else {
        return;
    };
    let dt = time.delta_secs();
    for (entity, mut w, mut transform, children) in &mut workers {
        w.clock += dt;
        let target = match w.phase {
            Phase::ToSite | Phase::Working => w.site,
            Phase::Returning => w.home,
        };
        let mut to = target - w.pos;
        if w.phase == Phase::Working {
            // Hammering: dust beside the building on each blow.
            if (w.clock % BLOW_SECS) < dt {
                spawn_dust(
                    &mut commands,
                    w.site + Vec2::new(-HEX_SIZE * 0.5, HEX_SIZE * 0.3),
                );
            }
            to = Vec2::ZERO;
        } else {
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
            }
        }
        transform.translation = Vec3::new(w.pos.x, w.pos.y, art::depth(w.pos.y));
        // Swap the look when the action or the heading changes.
        let want = look_for(&art, &w, to);
        if want != w.look {
            for child in children.into_iter().flat_map(|c| c.iter()) {
                if visuals.contains(child) {
                    commands.entity(child).try_despawn();
                }
            }
            art::attach_worker(
                &mut commands,
                &art,
                entity,
                want.0,
                want.1,
                art::team_colour(1),
                want.2,
                true,
            );
            w.look = want;
        }
    }
}

/// When a prop is harvested, show a worker gathering it for a couple of seconds.
fn harvest_effects(
    mut commands: Commands,
    art: Option<Res<Art>>,
    session: Res<Session>,
    world: Res<crate::world::WorldMap>,
    time: Res<Time>,
    mut gatherers: Query<(Entity, &mut Gatherer)>,
    mut seen: Local<u64>,
) {
    let Some(art) = art else {
        return;
    };
    for (entity, mut g) in &mut gatherers {
        g.left -= time.delta_secs();
        if g.left <= 0.0 {
            commands.entity(entity).try_despawn();
        }
    }
    if *seen == session.state.harvest_seq {
        return;
    }
    *seen = session.state.harvest_seq;
    let Some((q, r, index)) = session.state.last_harvest else {
        return;
    };
    let coord = tol_model::AxialCoord::new(q, r);
    let Some(prop) = tol_core::props::tile_props(&world.config, coord)
        .into_iter()
        .find(|p| p.index == index)
    else {
        return;
    };
    use tol_core::props::PropClass;
    let action = match prop.def.class {
        PropClass::Tree => "woodcutting",
        PropClass::Bush | PropClass::Crop => "food",
        PropClass::Rock | PropClass::Ore => "mining",
        PropClass::Decor => return,
    };
    if !art.has_worker(action, "front") {
        return;
    }
    // stand just in front of where the prop was
    let at = tile_pos((q, r))
        + Vec2::new(prop.dx, prop.dy * art::GROUND_Y) * HEX_SIZE
        + Vec2::new(0.0, -6.0);
    let root = commands
        .spawn((
            Transform::from_xyz(at.x, at.y, art::depth(at.y)),
            Visibility::default(),
            Gatherer {
                left: std::env::var("TOL_GATHER_SECS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(2.8),
            },
        ))
        .id();
    art::attach_worker(
        &mut commands,
        &art,
        root,
        action,
        "front",
        art::team_colour(1),
        false,
        false,
    );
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
