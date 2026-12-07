//! Roads: every finished building gets a road tile in front of its door, joined into one network that reaches the
//! town hall. Purely visual (the server has no roads).
//!
//! The network lives on the hex grid. Each building (and the town hall) has a door tile on its front side; door
//! tiles are linked with a minimum spanning tree whose edge costs are real routes (cheap over land, dear over
//! water, never through a building, discouraged behind one). A road tile is drawn as a hub plus one arm for each
//! neighbour it connects to, from small painted pieces per biome (dirt, desert, swamp, snow, and a shallow ford with
//! ferns over water), so any junction auto-tiles.

use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap, HashSet},
};

use bevy::prelude::*;
use tol_core::{hex, placement, worldgen};
use tol_model::{AxialCoord, BuildingKind, TerrainType};

use crate::{
    api::Session,
    art::{GROUND_Y, HEX_SIZE},
    world::{WorldMap, tile_pos},
};

/// Depth of the roads: above the terrain, below shadows and everything that stands.
const ROAD_Z: f32 = 0.8;
/// Cost of one step over land / over water / behind a building.
const LAND: u32 = 1;
const WATER: u32 = 5;
const BEHIND: u32 = 7;
/// Longest straight-line gap (tiles) between two doors that a road will try to join.
const REACH: i32 = 26;
/// World units of an arm piece and its feather margin (see tools/art/build_roads.py).
const ARM_LEN: f32 = 27.0;
const MARGIN: f32 = 5.0;

/// The painted set a tile uses.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Biome {
    Dirt,
    Desert,
    Swamp,
    Snow,
    Ford,
}

impl Biome {
    const ALL: [Self; 5] = [
        Self::Dirt,
        Self::Desert,
        Self::Swamp,
        Self::Snow,
        Self::Ford,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Dirt => "dirt",
            Self::Desert => "desert",
            Self::Swamp => "swamp",
            Self::Snow => "snow",
            Self::Ford => "ford",
        }
    }

    /// Road width in world units (as built by the art script).
    fn width(self) -> f32 {
        match self {
            Self::Dirt | Self::Snow => 11.0,
            Self::Desert | Self::Swamp => 12.0,
            Self::Ford => 15.0,
        }
    }

    fn of(terrain: TerrainType) -> Self {
        match terrain {
            TerrainType::Plains
            | TerrainType::Forest
            | TerrainType::Hills
            | TerrainType::FertileLand => Self::Dirt,
            TerrainType::Desert | TerrainType::CoastalLand => Self::Desert,
            TerrainType::Swamp => Self::Swamp,
            // there is no snow terrain yet; the cold mountains get the snow trail
            TerrainType::Mountains => Self::Snow,
            TerrainType::River | TerrainType::Lake => Self::Ford,
        }
    }
}

#[derive(Resource)]
struct RoadArt {
    pieces: HashMap<Biome, (Handle<Image>, Handle<Image>)>,
}

#[derive(Component)]
struct Road;

pub struct RoadsPlugin;

impl Plugin for RoadsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BuiltRoadTiles>()
            .init_resource::<DesireFade>()
            .add_systems(Startup, load_art)
            .add_systems(Update, (sync_roads, sync_desire, fade_desire).chain());
    }
}

fn load_art(mut commands: Commands, assets: Res<AssetServer>) {
    let pieces = Biome::ALL
        .iter()
        .map(|b| {
            (
                *b,
                (
                    assets.load(format!("roads/{}_arm.webp", b.name())),
                    assets.load(format!("roads/{}_hub.webp", b.name())),
                ),
            )
        })
        .collect();
    commands.insert_resource(RoadArt { pieces });
}

type Tile = (i32, i32);

fn terrain_at(world: &WorldMap, t: Tile) -> Option<TerrainType> {
    worldgen::generate_tile(&world.config, AxialCoord::new(t.0, t.1)).map(|g| g.terrain)
}

/// The two neighbours behind a tile (up the screen): a road there would run under the building's roof.
fn behind(t: Tile) -> [Tile; 2] {
    let here = tile_pos(t);
    let mut up: Vec<Tile> = hex::neighbors(AxialCoord::new(t.0, t.1))
        .iter()
        .map(|n| (n.q, n.r))
        .filter(|n| tile_pos(*n).y > here.y + 1.0)
        .collect();
    up.sort_by(|a, b| tile_pos(*b).y.total_cmp(&tile_pos(*a).y));
    [up[0], up[1]]
}

/// The tile where a building's road starts: the free land tile touching its footprint that is lowest on the
/// screen (nearest the viewer) and straightest below the door; if the front is taken, a side tile.
fn door_tile(
    world: &WorldMap,
    footprint: &[AxialCoord],
    centre: Tile,
    blocked: &HashSet<Tile>,
) -> Option<Tile> {
    let anchor = tile_pos(centre);
    footprint
        .iter()
        .flat_map(|c| hex::neighbors(*c))
        .map(|n| (n.q, n.r))
        .filter(|t| !blocked.contains(t))
        .filter(|t| terrain_at(world, *t).is_some_and(|x| x.is_claimable()))
        .min_by(|a, b| {
            let score = |t: &Tile| {
                let p = tile_pos(*t);
                p.y + (p.x - anchor.x).abs() * 0.8
            };
            score(a).total_cmp(&score(b))
        })
}

/// Cheapest walk between two tiles (Dijkstra on the hex grid).
fn route(
    world: &WorldMap,
    from: Tile,
    to: Tile,
    blocked: &HashSet<Tile>,
    discouraged: &HashSet<Tile>,
) -> Option<(u32, Vec<Tile>)> {
    let mut best: HashMap<Tile, u32> = HashMap::from([(from, 0)]);
    let mut came: HashMap<Tile, Tile> = HashMap::new();
    let mut heap = BinaryHeap::from([Reverse((0_u32, from))]);
    while let Some(Reverse((cost, at))) = heap.pop() {
        if at == to {
            let mut path = vec![at];
            let mut cur = at;
            while let Some(prev) = came.get(&cur) {
                path.push(*prev);
                cur = *prev;
            }
            path.reverse();
            return Some((cost, path));
        }
        if cost > best.get(&at).copied().unwrap_or(u32::MAX) {
            continue;
        }
        for n in hex::neighbors(AxialCoord::new(at.0, at.1)) {
            let next = (n.q, n.r);
            if blocked.contains(&next) || hex::distance(n, AxialCoord::new(to.0, to.1)) > REACH {
                continue;
            }
            let Some(terrain) = terrain_at(world, next) else {
                continue;
            };
            let mut step = if terrain.is_claimable() { LAND } else { WATER };
            if discouraged.contains(&next) {
                step += BEHIND;
            }
            let total = cost + step;
            if total < best.get(&next).copied().unwrap_or(u32::MAX) {
                best.insert(next, total);
                came.insert(next, at);
                heap.push(Reverse((total, next)));
            }
        }
    }
    None
}

/// Rebuild the roads whenever the set of finished buildings changes.
fn sync_roads(
    mut commands: Commands,
    session: Res<Session>,
    world: Res<WorldMap>,
    art: Option<Res<RoadArt>>,
    roads: Query<Entity, With<Road>>,
    mut last: Local<Vec<(BuildingKind, i32, i32)>>,
) {
    let (Some(art), Some(home), Some(economy)) = (art, session.state.home, &session.state.economy)
    else {
        return;
    };
    let mut nodes: Vec<(BuildingKind, i32, i32)> = economy
        .buildings
        .iter()
        .map(|b| (b.kind, b.q, b.r))
        .collect();
    nodes.sort_by_key(|(k, q, r)| (*q, *r, *k as u8));
    if *last == nodes {
        return;
    }
    *last = nodes.clone();
    for e in &roads {
        commands.entity(e).despawn();
    }
    if nodes.is_empty() {
        return;
    }
    // Footprints (and the town hall) are solid; the tiles behind them are discouraged.
    let capital = AxialCoord::new(home.0, home.1);
    let mut footprints: Vec<(Tile, Vec<AxialCoord>)> = vec![(home, vec![capital])];
    for (kind, q, r) in &nodes {
        footprints.push((
            (*q, *r),
            placement::footprint(*kind, AxialCoord::new(*q, *r)),
        ));
    }
    let blocked: HashSet<Tile> = footprints
        .iter()
        .flat_map(|(_, f)| f.iter().map(|c| (c.q, c.r)))
        .collect();
    let discouraged: HashSet<Tile> = footprints
        .iter()
        .flat_map(|(centre, _)| behind(*centre))
        .filter(|t| !blocked.contains(t))
        .collect();
    // Each building's door tile; the town hall is node 0. A building whose door is walled in gets no road.
    let doors: Vec<Option<Tile>> = footprints
        .iter()
        .map(|(centre, f)| door_tile(&world, f, *centre, &blocked))
        .collect();
    let Some(hub) = doors[0] else {
        return;
    };
    // Prim: keep joining the nearest unjoined door to the network.
    let mut joined: Vec<Tile> = vec![hub];
    let mut remaining: Vec<Tile> = doors[1..].iter().flatten().copied().collect();
    remaining.sort();
    remaining.dedup();
    remaining.retain(|d| *d != hub);
    let mut links: HashSet<(Tile, Tile)> = HashSet::new();
    let mut tiles: HashSet<Tile> = HashSet::from([hub]);
    while !remaining.is_empty() {
        let mut best: Option<(u32, Tile, Vec<Tile>)> = None;
        for &d in &remaining {
            for &j in &joined {
                if hex::distance(AxialCoord::new(d.0, d.1), AxialCoord::new(j.0, j.1)) > REACH {
                    continue;
                }
                if let Some((cost, path)) = route(&world, j, d, &blocked, &discouraged)
                    && best.as_ref().is_none_or(|(c, _, _)| cost < *c)
                {
                    best = Some((cost, d, path));
                }
            }
        }
        let Some((_, d, path)) = best else {
            break; // the rest cannot be reached
        };
        remaining.retain(|x| *x != d);
        for pair in path.windows(2) {
            links.insert((pair[0], pair[1]));
            links.insert((pair[1], pair[0]));
            tiles.insert(pair[0]);
            tiles.insert(pair[1]);
        }
        // every tile of the new road now belongs to the network a later door can join
        joined.extend(path.iter().copied());
        joined.sort();
        joined.dedup();
    }
    let road_tiles: HashSet<Tile> = tiles.clone();
    for t in tiles {
        spawn_tile(
            &mut commands,
            &world,
            &art,
            t,
            &links,
            1.0,
            1.0,
            (Road, BuiltRoad),
        );
    }
    commands.insert_resource(BuiltRoadTiles(road_tiles));
}

/// Marker of roads laid between buildings.
#[derive(Component)]
struct BuiltRoad;

/// The tiles the building roads cover (desire paths skip them).
#[derive(Resource, Default)]
struct BuiltRoadTiles(HashSet<Tile>);

/// One road tile: a hub plus an arm to every neighbour it links to, drawn from the biome's painted pieces.
/// `width` scales the road across (a worn footpath is narrower than a laid road); `extra` adds marker components.
#[allow(clippy::too_many_arguments)]
fn spawn_tile(
    commands: &mut Commands,
    world: &WorldMap,
    art: &RoadArt,
    t: Tile,
    links: &HashSet<(Tile, Tile)>,
    width: f32,
    alpha: f32,
    extra: impl Bundle,
) -> Option<Entity> {
    let terrain = terrain_at(world, t)?;
    let biome = Biome::of(terrain);
    let (arm, hubimg) = art.pieces.get(&biome)?;
    let flat = |c: AxialCoord| {
        let p = hex::hex_to_pixel(c, HEX_SIZE);
        Vec2::new(p.0, p.1)
    };
    let here = AxialCoord::new(t.0, t.1);
    let pos = tile_pos(t);
    let side = (biome.width() * width) + 2.0 * MARGIN;
    let tile = commands
        .spawn((
            extra,
            Transform::from_xyz(pos.x, pos.y, ROAD_Z).with_scale(Vec3::new(1.0, GROUND_Y, 1.0)),
            Visibility::default(),
        ))
        .with_children(|tile| {
            let mut hub_sprite = Sprite::from_image(hubimg.clone());
            hub_sprite.custom_size = Some(Vec2::splat(side));
            hub_sprite.color = Color::srgba(1.0, 1.0, 1.0, alpha);
            tile.spawn((hub_sprite, Transform::from_xyz(0.0, 0.0, 0.02), RoadPiece));
            for n in hex::neighbors(here) {
                if !links.contains(&(t, (n.q, n.r))) {
                    continue;
                }
                let d = flat(n) - flat(here);
                let mut sprite = Sprite::from_image(arm.clone());
                sprite.custom_size = Some(Vec2::new(ARM_LEN, side));
                sprite.color = Color::srgba(1.0, 1.0, 1.0, alpha);
                tile.spawn((
                    sprite,
                    bevy::sprite::Anchor(Vec2::new(-0.5, 0.0)),
                    Transform::from_xyz(0.0, 0.0, 0.0)
                        .with_rotation(Quat::from_rotation_z(d.y.atan2(d.x))),
                    RoadPiece,
                ));
            }
        })
        .id();
    Some(tile)
}

/// A sprite that belongs to a road tile (so its alpha can be animated).
#[derive(Component)]
struct RoadPiece;

/// A worn footpath tile, with how visible it is now and where that is heading.
#[derive(Component)]
struct DesireTile {
    tile: Tile,
}

/// Current visibility of each desire-path tile; it creeps towards the server's wear so paths fade in slowly.
#[derive(Resource, Default)]
struct DesireFade(HashMap<Tile, f32>);

/// Draw the worn ground the server reports: faint at first, clearer as traffic builds.
#[allow(clippy::too_many_arguments)]
fn sync_desire(
    mut commands: Commands,
    session: Res<Session>,
    world: Res<WorldMap>,
    art: Option<Res<RoadArt>>,
    built: Res<BuiltRoadTiles>,
    fade: Res<DesireFade>,
    old: Query<Entity, With<DesireTile>>,
    mut last: Local<(Vec<Tile>, usize)>,
) {
    let Some(art) = art else {
        return;
    };
    let mut worn_list: Vec<Tile> = session
        .state
        .traffic
        .iter()
        .map(|t| (t.q, t.r))
        .filter(|t| !built.0.contains(t))
        .collect();
    worn_list.sort_unstable();
    let key = (
        worn_list.clone(),
        session
            .state
            .economy
            .as_ref()
            .map_or(0, |e| e.buildings.len()),
    );
    if *last == key {
        return;
    }
    *last = key;
    for e in &old {
        commands.entity(e).despawn();
    }
    let worn: HashSet<Tile> = worn_list.into_iter().collect();
    // Never over a building.
    let mut solid: HashSet<Tile> = session.state.home.into_iter().collect();
    if let Some(e) = &session.state.economy {
        for b in &e.buildings {
            for t in placement::footprint(b.kind, AxialCoord::new(b.q, b.r)) {
                solid.insert((t.q, t.r));
            }
        }
    }
    let mut links: HashSet<(Tile, Tile)> = HashSet::new();
    for &t in &worn {
        for n in hex::neighbors(AxialCoord::new(t.0, t.1)) {
            if worn.contains(&(n.q, n.r)) {
                links.insert((t, (n.q, n.r)));
            }
        }
    }
    for &t in worn.iter().filter(|t| !solid.contains(*t)) {
        let alpha = fade.0.get(&t).copied().unwrap_or(0.0);
        spawn_tile(
            &mut commands,
            &world,
            &art,
            t,
            &links,
            0.65,
            alpha,
            DesireTile { tile: t },
        );
    }
}

/// Ease each desire-path tile's alpha towards the visibility its wear calls for (about 0.1 per second at most).
fn fade_desire(
    time: Res<Time>,
    session: Res<Session>,
    mut fade: ResMut<DesireFade>,
    tiles: Query<(&DesireTile, &Children)>,
    mut pieces: Query<&mut Sprite, With<RoadPiece>>,
) {
    let dt = time.delta_secs();
    for (tile, children) in &tiles {
        let target = session
            .state
            .traffic
            .iter()
            .find(|t| (t.q, t.r) == tile.tile)
            .map_or(0.0, |t| tol_core::traffic::visibility(t.wear))
            * 0.85;
        let current = fade.0.entry(tile.tile).or_insert(0.0);
        let step = 0.1 * dt;
        *current += (target - *current).clamp(-step, step);
        for child in children.iter() {
            if let Ok(mut sprite) = pieces.get_mut(child) {
                sprite.color = Color::srgba(1.0, 1.0, 1.0, *current);
            }
        }
    }
}
