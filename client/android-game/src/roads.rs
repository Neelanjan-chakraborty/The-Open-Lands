//! Roads: every finished building gets a dirt road from its front door, joined into one network that reaches the
//! town hall. Purely visual (the server has no roads).
//!
//! Each building (and the town hall) has a door node at the front of its tile. The nodes are linked with a minimum
//! spanning tree whose edge costs are real walking routes over the hex grid (around other buildings, never over
//! water); each route is smoothed with a Catmull-Rom spline and drawn as a ribbon on the ground.

use std::collections::{HashMap, HashSet, VecDeque};

use bevy::{asset::RenderAssetUsages, mesh::PrimitiveTopology, prelude::*};
use tol_core::{hex, placement, worldgen};
use tol_model::{AxialCoord, BuildingKind};

use crate::{
    api::Session,
    art::{GROUND_Y, HEX_SIZE},
    world::{WorldMap, tile_pos},
};

/// Depth of the roads: above the terrain, below shadows and everything that stands.
const ROAD_Z: f32 = 0.8;
/// Road width on screen (world units).
const WIDTH: f32 = 8.0;
/// How far in front of the tile centre the door is (towards the viewer).
const DOOR: f32 = HEX_SIZE * 0.55;
/// Longest walk, in tiles, a road will make to join two doors.
const MAX_STEPS: usize = 30;

#[derive(Component)]
struct Road;

pub struct RoadsPlugin;

impl Plugin for RoadsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, sync_roads);
    }
}

fn door_of(tile: (i32, i32)) -> Vec2 {
    tile_pos(tile) + Vec2::new(0.0, -DOOR * GROUND_Y.max(0.8))
}

/// Shortest walk between two tiles around `blocked`, over land (breadth first on the hex grid).
fn walk(
    world: &WorldMap,
    from: AxialCoord,
    to: AxialCoord,
    blocked: &HashSet<(i32, i32)>,
) -> Option<Vec<AxialCoord>> {
    let mut came: HashMap<(i32, i32), (i32, i32)> = HashMap::new();
    let mut queue = VecDeque::from([from]);
    let mut seen: HashSet<(i32, i32)> = HashSet::from([(from.q, from.r)]);
    while let Some(c) = queue.pop_front() {
        if c == to {
            let mut path = vec![c];
            let mut at = (c.q, c.r);
            while let Some(prev) = came.get(&at) {
                path.push(AxialCoord::new(prev.0, prev.1));
                at = *prev;
            }
            path.reverse();
            return Some(path);
        }
        for n in hex::neighbors(c) {
            let key = (n.q, n.r);
            if seen.contains(&key) || hex::distance(n, to) > MAX_STEPS as i32 {
                continue;
            }
            let land =
                worldgen::generate_tile(&world.config, n).is_some_and(|t| t.terrain.is_claimable());
            if !land || (blocked.contains(&key) && n != to) {
                continue;
            }
            seen.insert(key);
            came.insert(key, (c.q, c.r));
            queue.push_back(n);
        }
    }
    None
}

/// A Catmull-Rom spline through `points`, sampled finely.
fn smooth(points: &[Vec2]) -> Vec<Vec2> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut out = Vec::new();
    for i in 0..points.len() - 1 {
        let p0 = points[i.saturating_sub(1)];
        let (p1, p2) = (points[i], points[i + 1]);
        let p3 = points[(i + 2).min(points.len() - 1)];
        for s in 0..8 {
            let t = s as f32 / 8.0;
            let (t2, t3) = (t * t, t * t * t);
            out.push(
                0.5 * ((2.0 * p1)
                    + (p2 - p0) * t
                    + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
                    + (3.0 * p1 - p0 - 3.0 * p2 + p3) * t3),
            );
        }
    }
    out.push(points[points.len() - 1]);
    out
}

/// A flat ribbon along `line`, `width` wide, with a vertex colour (so edges can be soft).
fn ribbon(line: &[Vec2], width: f32, centre: Color, edge: Color) -> Mesh {
    let mut positions = Vec::new();
    let mut colours = Vec::new();
    let mut indices = Vec::new();
    let (c, e) = (
        centre.to_linear().to_f32_array(),
        edge.to_linear().to_f32_array(),
    );
    for (i, p) in line.iter().enumerate() {
        let before = line[i.saturating_sub(1)];
        let after = line[(i + 1).min(line.len() - 1)];
        let dir = (after - before).try_normalize().unwrap_or(Vec2::X);
        let normal = Vec2::new(-dir.y, dir.x) * width * 0.5;
        // left edge, middle, right edge: a soft fall-off at the sides
        for (point, colour) in [(*p + normal, e), (*p, c), (*p - normal, e)] {
            positions.push([point.x, point.y, 0.0]);
            colours.push(colour);
        }
        if i + 1 < line.len() {
            let b = (i * 3) as u32;
            for (x, y, z) in [(0, 1, 3), (1, 4, 3), (1, 2, 4), (2, 5, 4)] {
                indices.extend([b + x, b + y, b + z]);
            }
        }
    }
    let n = positions.len();
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colours);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 0.0, 1.0]; n]);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.0, 0.0]; n]);
    mesh.insert_indices(bevy::mesh::Indices::U32(indices));
    mesh
}

/// Rebuild the roads whenever the set of finished buildings changes.
fn sync_roads(
    mut commands: Commands,
    session: Res<Session>,
    world: Res<WorldMap>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    roads: Query<Entity, With<Road>>,
    mut last: Local<Vec<(BuildingKind, i32, i32)>>,
) {
    let (Some(home), Some(economy)) = (session.state.home, &session.state.economy) else {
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
    // Tiles a road may not cross: every building's footprint and the town hall.
    let mut blocked: HashSet<(i32, i32)> = HashSet::from([home]);
    for (kind, q, r) in &nodes {
        for t in placement::footprint(*kind, AxialCoord::new(*q, *r)) {
            blocked.insert((t.q, t.r));
        }
    }
    // Node 0 is the town hall; the rest are the buildings.
    let tiles: Vec<(i32, i32)> = std::iter::once(home)
        .chain(nodes.iter().map(|(_, q, r)| (*q, *r)))
        .collect();
    // Link nodes with a minimum spanning tree (Prim): repeatedly join the nearest unjoined node to the network.
    let mut joined = vec![0_usize];
    let mut remaining: Vec<usize> = (1..tiles.len()).collect();
    let mut edges: Vec<Vec<AxialCoord>> = Vec::new();
    while !remaining.is_empty() {
        let mut best: Option<(usize, Vec<AxialCoord>)> = None;
        for &r in &remaining {
            for &j in &joined {
                let (a, b) = (tiles[j], tiles[r]);
                if hex::distance(AxialCoord::new(a.0, a.1), AxialCoord::new(b.0, b.1))
                    > MAX_STEPS as i32
                {
                    continue;
                }
                if let Some(path) = walk(
                    &world,
                    AxialCoord::new(a.0, a.1),
                    AxialCoord::new(b.0, b.1),
                    &blocked,
                ) && best.as_ref().is_none_or(|(_, p)| path.len() < p.len())
                {
                    best = Some((r, path));
                }
            }
        }
        let Some((r, path)) = best else {
            break; // the rest cannot be reached by land
        };
        joined.push(r);
        remaining.retain(|x| *x != r);
        edges.push(path);
    }
    let fill = materials.add(ColorMaterial {
        alpha_mode: bevy::sprite_render::AlphaMode2d::Blend,
        ..default()
    });
    for path in edges {
        let first = path[0];
        let last_tile = path[path.len() - 1];
        // door, the tile centres between (nudged so the road is not ruler straight), door
        let mut points = vec![door_of((first.q, first.r))];
        for (i, t) in path
            .iter()
            .enumerate()
            .skip(1)
            .take(path.len().saturating_sub(2))
        {
            let h = tol_core::visual::tile_hash(3, t.q, t.r, 0xA0AD + i as u64);
            let jitter = Vec2::new(
                tol_core::visual::unit(h) - 0.5,
                tol_core::visual::unit(h >> 11) - 0.5,
            ) * HEX_SIZE
                * 0.5;
            points.push(tile_pos((t.q, t.r)) + jitter);
        }
        points.push(door_of((last_tile.q, last_tile.r)));
        let line = smooth(&points);
        // dark edge first, then the lighter dirt on top
        for (width, centre, edge, z) in [
            (
                WIDTH * 1.5,
                Color::srgba(0.36, 0.27, 0.17, 0.55),
                Color::srgba(0.36, 0.27, 0.17, 0.0),
                ROAD_Z,
            ),
            (
                WIDTH,
                Color::srgba(0.70, 0.58, 0.38, 0.95),
                Color::srgba(0.62, 0.50, 0.32, 0.55),
                ROAD_Z + 0.01,
            ),
        ] {
            commands.spawn((
                Mesh2d(meshes.add(ribbon(&line, width, centre, edge))),
                MeshMaterial2d(fill.clone()),
                Transform::from_xyz(0.0, 0.0, z),
                Road,
            ));
        }
    }
}
