//! The visible world: tiles are streamed in around the camera and dropped when far away, so the player can
//! pan across the whole map. Terrain comes from the deterministic generator (same on every client).

use std::collections::HashSet;

use bevy::{prelude::*, window::PrimaryWindow};
use tol_config::WorldConfig;
use tol_core::{hex, worldgen};
use tol_model::{AxialCoord, TerrainType};

use crate::art::{self, HEX_SIZE, TileOf, TileSpec};

/// Where to start when the mirror does not say where the player's settlement is (dev only).
pub const DEFAULT_START: AxialCoord = AxialCoord::new(38, 176);
/// New tiles started per frame (each is then baked a few per frame too).
const SPAWN_PER_FRAME: usize = 40;
/// Tiles are kept this many hexes beyond the visible edge so panning never shows holes.
const MARGIN_HEXES: f32 = 2.0;

/// Collision zones: circles on the ground where nothing else may stand. Buildings and units are fixed
/// blockers; props register their footprint so later props (and anything else) keep clear of them.
#[derive(Resource, Default)]
pub struct Blockers {
    /// Circles for the live world (buildings and armies from the mirror); replaced whenever it changes.
    pub live: Vec<(Vec2, f32)>,
    /// Circles for the offline showcase.
    pub showcase: Vec<(Vec2, f32)>,
    props: std::collections::HashMap<(i32, i32), Vec<(Vec2, f32)>>,
}

impl Blockers {
    /// Would a footprint of radius `r` at `pos` (on `tile`) touch anything?
    pub fn hits(&self, tile: (i32, i32), pos: Vec2, r: f32) -> bool {
        let touches = |(c, cr): &(Vec2, f32)| c.distance(pos) < cr + r;
        if self.live.iter().chain(&self.showcase).any(touches) {
            return true;
        }
        let here = AxialCoord::new(tile.0, tile.1);
        std::iter::once(here)
            .chain(hex::neighbors(here))
            .filter_map(|t| self.props.get(&(t.q, t.r)))
            .any(|circles| circles.iter().any(touches))
    }

    pub fn add_prop(&mut self, tile: (i32, i32), pos: Vec2, r: f32) {
        self.props.entry(tile).or_default().push((pos, r));
    }

    fn forget_tiles(&mut self, gone: &HashSet<(i32, i32)>) {
        self.props.retain(|t, _| !gone.contains(t));
    }
}

/// Remove every prop that overlaps the circle (a building or unit just appeared there).
pub fn clear_props(
    commands: &mut Commands,
    props: &Query<(Entity, &art::Prop)>,
    pos: Vec2,
    r: f32,
) {
    for (entity, prop) in props {
        if prop.pos.distance(pos) < r + prop.radius {
            commands.entity(entity).despawn();
        }
    }
}

#[derive(Resource)]
pub struct WorldMap {
    pub config: WorldConfig,
    pub spawned: HashSet<(i32, i32)>,
}

impl WorldMap {
    pub fn new(config: WorldConfig) -> Self {
        Self {
            config,
            spawned: HashSet::new(),
        }
    }

    /// World-space bounds of the whole map, for clamping the camera.
    pub fn bounds(&self) -> Rect {
        let corners = [
            (0, 0),
            (self.config.width - 1, 0),
            (0, self.config.height - 1),
            (self.config.width - 1, self.config.height - 1),
        ]
        .map(|(c, r)| {
            let (x, y) = hex::hex_to_pixel(hex::from_offset(c, r), HEX_SIZE);
            Vec2::new(x, y)
        });
        let min = corners.iter().fold(Vec2::splat(f32::MAX), |a, b| a.min(*b));
        let max = corners.iter().fold(Vec2::splat(f32::MIN), |a, b| a.max(*b));
        Rect::from_corners(min, max)
    }
}

pub fn tile_pos(coord: impl Into<(i32, i32)>) -> Vec2 {
    let (q, r) = coord.into();
    let (x, y) = hex::hex_to_pixel(AxialCoord::new(q, r), HEX_SIZE);
    Vec2::new(x, y)
}

/// Everything needed to draw `coord`, or `None` outside the map.
fn tile_spec(config: &WorldConfig, coord: AxialCoord) -> Option<TileSpec> {
    let generated = worldgen::generate_tile(config, coord)?;
    let neighbours = hex::neighbors(coord).map(|n| {
        let known = worldgen::generate_tile(config, n);
        (
            (n.q, n.r),
            tile_pos((n.q, n.r)),
            known.as_ref().map_or(generated.terrain, |g| g.terrain),
            known.is_some(),
        )
    });
    Some(TileSpec {
        seed: config.seed,
        q: coord.q,
        r: coord.r,
        terrain: generated.terrain,
        centre: tile_pos((coord.q, coord.r)),
        neighbours,
    })
}

/// Pick a land tile near `near` (used for the dev start and the showcase).
pub fn nearest_land(config: &WorldConfig, near: AxialCoord) -> AxialCoord {
    hex::spiral(near, 12)
        .into_iter()
        .find(|c| {
            worldgen::generate_tile(config, *c)
                .is_some_and(|t| !matches!(t.terrain, TerrainType::Lake | TerrainType::River))
        })
        .unwrap_or(near)
}

/// Tiles whose centre is inside the camera view plus a margin.
fn wanted_tiles(center: Vec2, half: Vec2) -> Vec<(i32, i32)> {
    let margin = Vec2::new(
        MARGIN_HEXES * HEX_SIZE * 3.0_f32.sqrt(),
        MARGIN_HEXES * HEX_SIZE * 1.5,
    );
    let (lo, hi) = (center - half - margin, center + half + margin);
    let (r0, r1) = (
        (lo.y / (1.5 * HEX_SIZE)).floor() as i32,
        (hi.y / (1.5 * HEX_SIZE)).ceil() as i32,
    );
    let mut out = Vec::new();
    for r in r0..=r1 {
        let shift = r as f32 / 2.0;
        let (q0, q1) = (
            (lo.x / (HEX_SIZE * 3.0_f32.sqrt()) - shift).floor() as i32,
            (hi.x / (HEX_SIZE * 3.0_f32.sqrt()) - shift).ceil() as i32,
        );
        out.extend((q0..=q1).map(|q| (q, r)));
    }
    out
}

/// The camera tile, zoom and window size the streamer last finished for.
type ViewKey = (i32, i32, u32, u32, u32);

#[allow(clippy::too_many_arguments)]
pub fn stream_tiles(
    mut commands: Commands,
    camera: Query<(&Transform, &Projection), With<Camera2d>>,
    window: Query<&Window, With<PrimaryWindow>>,
    art: Option<Res<art::Art>>,
    mut world: ResMut<WorldMap>,
    mut blockers: ResMut<Blockers>,
    mut pending: ResMut<art::PendingTiles>,
    tiles: Query<(Entity, &TileOf)>,
    mut settled: Local<Option<ViewKey>>,
) {
    let (Ok((transform, Projection::Orthographic(ortho))), Ok(window), Some(_art)) =
        (camera.single(), window.single(), art)
    else {
        return;
    };
    let half = Vec2::new(window.width(), window.height()) * 0.5 * ortho.scale;
    let center = transform.translation.truncate();
    // Nothing to do while the camera sits on the same tile at the same zoom and everything wanted exists:
    // rebuilding the wanted set (hundreds of tiles, hash sets, a sort) every frame is wasted work on a phone.
    let centre_tile = hex::pixel_to_hex(center.x, center.y, HEX_SIZE);
    let key = (
        centre_tile.q,
        centre_tile.r,
        ortho.scale.to_bits(),
        window.width().to_bits(),
        window.height().to_bits(),
    );
    if *settled == Some(key) {
        return;
    }
    *settled = None;
    let wanted = wanted_tiles(center, half);
    let wanted_set: HashSet<(i32, i32)> = wanted.iter().copied().collect();

    // Drop what is well outside the view (one extra ring of margin before dropping, so edges do not flicker).
    let keep = wanted_tiles(center, half + Vec2::splat(2.0 * HEX_SIZE * 3.0_f32.sqrt()));
    let keep_set: HashSet<(i32, i32)> = keep.into_iter().collect();
    let gone: HashSet<(i32, i32)> = world
        .spawned
        .iter()
        .filter(|t| !keep_set.contains(*t))
        .copied()
        .collect();
    if !gone.is_empty() {
        for (entity, tile) in &tiles {
            if gone.contains(&tile.0) {
                commands.entity(entity).despawn();
            }
        }
        world.spawned.retain(|t| !gone.contains(t));
        pending.0.retain(|spec| !gone.contains(&(spec.q, spec.r)));
        blockers.forget_tiles(&gone);
    }

    // Start the nearest missing tiles first.
    let mut missing: Vec<(i32, i32)> = wanted
        .into_iter()
        .filter(|t| wanted_set.contains(t) && !world.spawned.contains(t))
        .collect();
    missing.sort_by_key(|(q, r)| hex::distance(centre_tile, AxialCoord::new(*q, *r)));
    if missing.len() <= SPAWN_PER_FRAME {
        *settled = Some(key);
    }
    for (q, r) in missing.into_iter().take(SPAWN_PER_FRAME) {
        let coord = AxialCoord::new(q, r);
        world.spawned.insert((q, r)); // also when outside the map, so it is not retried every frame
        if let Some(spec) = tile_spec(&world.config, coord) {
            pending.0.push(spec);
        }
    }
}
