use std::collections::{HashMap, HashSet};

mod live;

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};
use tol_config::WorldConfig;
use tol_core::{hex, worldgen};
use tol_model::{AxialCoord, TerrainType};

const HEX_SIZE: f32 = 18.0;
const BACKDROP_RADIUS: i32 = 6;
const WORLD_CENTER: AxialCoord = AxialCoord::new(8, 8);

#[bevy_main]
pub fn main() {
    App::new()
        .insert_resource(ClearColor(Color::srgb(0.035, 0.048, 0.042)))
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "The Open Lands".to_string(),
                resolution: (720u32, 1280u32).into(),
                resizable: true,
                ..default()
            }),
            ..default()
        }))
        .add_plugins(live::LivePlugin)
        .add_systems(Startup, setup)
        .add_systems(Update, (live::hud, tint_owned_tiles))
        .run();
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
) {
    commands.spawn((Camera2d, Transform::from_xyz(0.0, 0.0, 100.0)));

    let mesh = meshes.add(build_hex_mesh(HEX_SIZE * 0.94));
    let mut palette: HashMap<TerrainType, Handle<ColorMaterial>> = HashMap::new();
    for terrain in TerrainType::ALL {
        palette.insert(terrain, materials.add(terrain_color(terrain)));
    }

    let config = WorldConfig {
        seed: 42,
        width: 256,
        height: 256,
        chunk_size: 16,
    };

    let mut layout = TileLayout::default();
    let coords = hex::spiral(WORLD_CENTER, BACKDROP_RADIUS);
    let pixels = coords
        .iter()
        .map(|coord| hex::hex_to_pixel(*coord, HEX_SIZE))
        .collect::<Vec<_>>();
    let center_x = pixels.iter().map(|(x, _)| x).sum::<f32>() / pixels.len() as f32;
    let center_y = pixels.iter().map(|(_, y)| y).sum::<f32>() / pixels.len() as f32;

    for (coord, (x, y)) in coords.into_iter().zip(pixels) {
        let Some(generated) = worldgen::generate_tile(&config, coord) else {
            continue;
        };
        let Some(material) = palette.get(&generated.terrain) else {
            continue;
        };

        commands.spawn((
            Mesh2d(mesh.clone()),
            MeshMaterial2d(material.clone()),
            Transform::from_xyz(x - center_x, y - center_y, 0.0),
        ));
        layout.0.insert(
            (coord.q, coord.r),
            Vec3::new(x - center_x, y - center_y, 1.0),
        );
    }

    commands.insert_resource(Overlays {
        mesh: meshes.add(build_hex_mesh(HEX_SIZE * 0.6)),
        mine: materials.add(ColorMaterial::from_color(Color::srgba(
            0.95, 0.80, 0.25, 0.85,
        ))),
        other: materials.add(ColorMaterial::from_color(Color::srgba(
            0.80, 0.30, 0.30, 0.75,
        ))),
        spawned: HashMap::new(),
    });
    commands.insert_resource(layout);
    spawn_title(&mut commands);
}

/// Screen position of each backdrop tile, so live ownership can be drawn on it.
#[derive(Resource, Default)]
struct TileLayout(HashMap<(i32, i32), Vec3>);

#[derive(Resource)]
struct Overlays {
    mesh: Handle<Mesh>,
    mine: Handle<ColorMaterial>,
    other: Handle<ColorMaterial>,
    spawned: HashMap<(i32, i32), (Entity, bool)>,
}

/// Mark tiles somebody holds (gold: where I have a building, red: others),
/// following the live mirror as it changes.
fn tint_owned_tiles(
    state: Res<live::LiveState>,
    layout: Option<Res<TileLayout>>,
    overlays: Option<ResMut<Overlays>>,
    mut commands: Commands,
) {
    let (Some(layout), Some(mut overlays)) = (layout, overlays) else {
        return;
    };
    let wanted: HashMap<(i32, i32), bool> = state
        .current
        .tiles
        .iter()
        .map(|tile| ((tile.q, tile.r), tile.mine))
        .collect();
    let stale: Vec<(i32, i32)> = overlays
        .spawned
        .iter()
        .filter(|(key, (_, mine))| wanted.get(key) != Some(mine))
        .map(|(key, _)| *key)
        .collect();
    for key in stale {
        if let Some((entity, _)) = overlays.spawned.remove(&key) {
            commands.entity(entity).despawn();
        }
    }
    let present: HashSet<(i32, i32)> = overlays.spawned.keys().copied().collect();
    for (key, mine) in wanted {
        if present.contains(&key) {
            continue;
        }
        let Some(at) = layout.0.get(&key) else {
            continue;
        };
        let material = if mine {
            overlays.mine.clone()
        } else {
            overlays.other.clone()
        };
        let entity = commands
            .spawn((
                Mesh2d(overlays.mesh.clone()),
                MeshMaterial2d(material),
                Transform::from_translation(*at),
            ))
            .id();
        overlays.spawned.insert(key, (entity, mine));
    }
}

fn build_hex_mesh(size: f32) -> Mesh {
    let mut positions = Vec::with_capacity(7);
    positions.push([0.0, 0.0, 0.0]);
    for index in 0..6 {
        let angle = std::f32::consts::FRAC_PI_6 + index as f32 * std::f32::consts::FRAC_PI_3;
        positions.push([size * angle.cos(), size * angle.sin(), 0.0]);
    }

    let indices = vec![0, 1, 2, 0, 2, 3, 0, 3, 4, 0, 4, 5, 0, 5, 6, 0, 6, 1];
    let normals = vec![[0.0, 0.0, 1.0]; 7];
    let uvs = vec![[0.5, 0.5]; 7];

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

fn terrain_color(terrain: TerrainType) -> ColorMaterial {
    let (r, g, b) = match terrain {
        TerrainType::Plains => (0.38, 0.46, 0.27),
        TerrainType::Forest => (0.20, 0.34, 0.22),
        TerrainType::Mountains => (0.42, 0.40, 0.37),
        TerrainType::Hills => (0.47, 0.43, 0.29),
        TerrainType::Desert => (0.68, 0.58, 0.38),
        TerrainType::River => (0.20, 0.42, 0.45),
        TerrainType::Lake => (0.14, 0.30, 0.36),
        TerrainType::Swamp => (0.28, 0.34, 0.25),
        TerrainType::FertileLand => (0.48, 0.53, 0.26),
        TerrainType::CoastalLand => (0.54, 0.58, 0.42),
    };
    ColorMaterial::from_color(Color::srgb(r, g, b))
}

fn spawn_title(commands: &mut Commands) {
    commands.spawn((
        Text::new("THE OPEN LANDS"),
        TextFont::from_font_size(52.0),
        TextColor(Color::srgb(0.94, 0.89, 0.74)),
        TextLayout::justify(Justify::Center),
        Node {
            position_type: PositionType::Absolute,
            top: Val::Percent(9.0),
            width: Val::Percent(100.0),
            justify_content: JustifyContent::Center,
            ..default()
        },
    ));

    commands.spawn((
        Text::new("A shared frontier, seeded once and remembered."),
        TextFont::from_font_size(18.0),
        TextColor(Color::srgb(0.64, 0.70, 0.60)),
        TextLayout::justify(Justify::Center),
        Node {
            position_type: PositionType::Absolute,
            top: Val::Percent(16.0),
            width: Val::Percent(100.0),
            justify_content: JustifyContent::Center,
            ..default()
        },
    ));

    commands.spawn((
        live::LiveHud,
        Text::new("live state off"),
        TextFont::from_font_size(14.0),
        TextColor(Color::srgb(0.85, 0.85, 0.70)),
        TextLayout::justify(Justify::Center),
        Node {
            position_type: PositionType::Absolute,
            bottom: Val::Percent(12.0),
            width: Val::Percent(100.0),
            justify_content: JustifyContent::Center,
            ..default()
        },
    ));

    commands.spawn((
        Text::new("PHASE I  /  WORLD FOUNDATION"),
        TextFont::from_font_size(13.0),
        TextColor(Color::srgb(0.52, 0.60, 0.51)),
        TextLayout::justify(Justify::Center),
        Node {
            position_type: PositionType::Absolute,
            bottom: Val::Percent(7.0),
            width: Val::Percent(100.0),
            justify_content: JustifyContent::Center,
            ..default()
        },
    ));
}
