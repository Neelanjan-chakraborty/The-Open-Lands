//! The minimap, bottom left: the whole world at one pixel per tile (terrain from the shared generator, painted a
//! few rows per frame), your land and other players' land outlined in gold and red, your capital as a white mark,
//! unexplored land under cloud, and a frame showing what the camera sees. Press or drag on it to move the camera
//! there; the home button flies the camera back to the capital.

use bevy::{
    asset::RenderAssetUsages,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    window::PrimaryWindow,
};
use tol_core::{hex, worldgen};
use tol_model::{AxialCoord, TerrainType};

use crate::{
    api::Session,
    art::{GROUND_Y, HEX_SIZE},
    fog::Explored,
    hud::{HudRect, Icons},
    ui::{Action, Tappable},
    world::WorldMap,
};

/// World rows painted per frame while the base map fills in.
const ROWS_PER_FRAME: i32 = 8;
const GOLD: [u8; 3] = [255, 205, 70];
const RED: [u8; 3] = [236, 82, 70];
/// Unexplored land: the colour of the clouds over it.
const CLOUD: [u8; 3] = [208, 220, 230];

#[derive(Resource)]
struct MiniMap {
    image: Handle<Image>,
    width: i32,
    height: i32,
    /// Terrain colours, RGBA, row 0 at the top (north).
    base: Vec<u8>,
    rows_done: i32,
    painted_revision: Option<u64>,
    painted_explored: u64,
    painted_rows: i32,
    dragging: bool,
    /// The finger went down on the map: letting go closes the card.
    dragged: bool,
}

/// Whether the map is unfolded; the button below it always shows.
#[derive(Resource)]
pub struct MapOpen(pub bool);

#[derive(Component)]
struct MapCardRoot;
#[derive(Component)]
struct MapNode;
#[derive(Component)]
struct ViewFrame;

pub struct MiniMapPlugin;

impl Plugin for MiniMapPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(MapOpen(std::env::var_os("TOL_MAP").is_some()))
            .add_systems(
                Update,
                (
                    setup
                        .run_if(resource_exists::<WorldMap>)
                        .run_if(not(resource_exists::<MiniMap>)),
                    (fill_base, paint, map_card, drag, place_frame)
                        .chain()
                        .run_if(resource_exists::<MiniMap>),
                )
                    .chain(),
            );
    }
}

fn terrain_rgb(t: TerrainType) -> [u8; 3] {
    match t {
        TerrainType::Plains => [112, 150, 70],
        TerrainType::Forest => [52, 98, 56],
        TerrainType::Mountains => [132, 128, 122],
        TerrainType::Hills => [150, 140, 84],
        TerrainType::Desert => [214, 190, 120],
        TerrainType::River => [70, 140, 190],
        TerrainType::Lake => [46, 104, 168],
        TerrainType::Swamp => [84, 104, 74],
        TerrainType::FertileLand => [140, 170, 70],
        TerrainType::CoastalLand => [200, 190, 140],
    }
}

fn setup(
    mut commands: Commands,
    world: Res<WorldMap>,
    mut images: ResMut<Assets<Image>>,
    icons: Res<Icons>,
) {
    let (w, h) = (world.config.width, world.config.height);
    let image = Image::new_fill(
        Extent3d {
            width: w as u32,
            height: h as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        &[18, 26, 20, 255],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    let handle = images.add(image);
    commands.insert_resource(MiniMap {
        image: handle.clone(),
        width: w,
        height: h,
        base: [18, 26, 20, 255].repeat((w * h) as usize),
        rows_done: 0,
        painted_revision: None,
        painted_explored: u64::MAX,
        painted_rows: -1,
        dragging: false,
        dragged: false,
    });
    commands
        .spawn((
            HudRect,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(8.0),
                bottom: Val::Px(8.0),
                ..default()
            },
        ))
        .with_children(|root| {
            // the buttons: open the map card, and fly home
            root.spawn(Node {
                column_gap: Val::Px(4.0),
                ..default()
            })
            .with_children(|row| {
                for (action, icon) in [(Action::ToggleMap, "map"), (Action::MapHome, "home")] {
                    row.spawn((
                        Tappable {
                            action,
                            enabled: true,
                        },
                        Node {
                            width: Val::Px(44.0),
                            height: Val::Px(44.0),
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            ..default()
                        },
                        crate::theme::button(true),
                    ))
                    .with_child(icons.node("ui", icon));
                }
            });
        });
}

/// The map card: opens with the map button, shows the world (fog, outlines) with a frame for what the camera sees.
/// Press or drag on the map to fly the camera there; letting go closes the card.
fn map_card(
    mut commands: Commands,
    open: Res<MapOpen>,
    map: Res<MiniMap>,
    icons: Res<Icons>,
    roots: Query<Entity, With<MapCardRoot>>,
    mut shown: Local<bool>,
) {
    if open.0 == *shown {
        return;
    }
    *shown = open.0;
    for e in &roots {
        commands.entity(e).despawn();
    }
    if !open.0 {
        return;
    }
    let card = crate::cards::spawn_card(&mut commands, MapCardRoot, Action::DismissCard, 0.0);
    commands.entity(card).with_children(|card| {
        card.spawn(Node {
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            ..default()
        })
        .with_children(|bar| {
            bar.spawn((
                Text::new("World map"),
                TextFont::from_font_size(19.0),
                TextColor(Color::srgb(0.93, 0.74, 0.30)),
            ));
            bar.spawn((
                Tappable {
                    action: Action::MapHome,
                    enabled: true,
                },
                Node {
                    width: Val::Px(44.0),
                    height: Val::Px(44.0),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    ..default()
                },
                crate::theme::button(true),
            ))
            .with_child(icons.node("ui", "home"));
        });
        card.spawn((
            MapNode,
            ImageNode::new(map.image.clone()),
            Node {
                // a square that fits the screen's height
                width: Val::Vh(54.0),
                height: Val::Vh(54.0),
                align_self: AlignSelf::Center,
                overflow: Overflow::clip(),
                ..default()
            },
        ))
        .with_child((
            ViewFrame,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(8.0),
                height: Val::Percent(5.0),
                border: UiRect::all(Val::Px(1.5)),
                ..default()
            },
            BorderColor::all(Color::WHITE),
        ));
    });
}

/// Paint the terrain colours a few rows per frame, so the start-up never stalls.
fn fill_base(mut map: ResMut<MiniMap>, world: Res<WorldMap>) {
    if map.rows_done >= map.height {
        return;
    }
    let end = (map.rows_done + ROWS_PER_FRAME).min(map.height);
    for row in map.rows_done..end {
        for col in 0..map.width {
            let coord = hex::from_offset(col, row);
            let rgb = worldgen::generate_tile(&world.config, coord)
                .map_or([18, 26, 20], |t| terrain_rgb(t.terrain));
            // north (high rows) at the top of the image
            let y = map.height - 1 - row;
            let o = ((y * map.width + col) * 4) as usize;
            map.base[o..o + 3].copy_from_slice(&rgb);
        }
    }
    map.rows_done = end;
}

/// Blend `rgb` over what is at `coord` by `alpha` (0..=1).
fn blend(data: &mut [u8], width: i32, height: i32, coord: AxialCoord, rgb: [u8; 3], alpha: f32) {
    let (col, row) = hex::to_offset(coord);
    if col < 0 || row < 0 || col >= width || row >= height {
        return;
    }
    let o = (((height - 1 - row) * width + col) * 4) as usize;
    for k in 0..3 {
        data[o + k] = (f32::from(data[o + k]) * (1.0 - alpha) + f32::from(rgb[k]) * alpha) as u8;
    }
}

/// Outline and softly fill a set of tiles: the border pixels (a neighbour outside the set) in full colour.
fn outline(
    data: &mut [u8],
    (w, h): (i32, i32),
    tiles: &std::collections::HashSet<(i32, i32)>,
    rgb: [u8; 3],
) {
    for &(q, r) in tiles {
        let at = AxialCoord::new(q, r);
        let edge = hex::neighbors(at)
            .iter()
            .any(|n| !tiles.contains(&(n.q, n.r)));
        blend(data, w, h, at, rgb, if edge { 1.0 } else { 0.38 });
    }
}

/// Base terrain, the clouds over unexplored land and the ownership outlines, whenever any of them changed.
fn paint(
    mut map: ResMut<MiniMap>,
    session: Res<Session>,
    explored: Res<Explored>,
    mut images: ResMut<Assets<Image>>,
) {
    let revision = session.state.revision;
    if map.painted_revision == Some(revision)
        && map.painted_rows == map.rows_done
        && map.painted_explored == explored.rev
    {
        return;
    }
    map.painted_revision = Some(revision);
    map.painted_rows = map.rows_done;
    map.painted_explored = explored.rev;
    let (w, h) = (map.width, map.height);
    let Some(mut image) = images.get_mut(&map.image) else {
        return;
    };
    let Some(data) = image.data.as_mut() else {
        return;
    };
    data.copy_from_slice(&map.base);
    // Unexplored land is cloud: a chunk (4x4 tiles) at a time, a little of the terrain showing through.
    if explored.known() {
        for row in 0..h {
            for col in 0..w {
                let at = hex::from_offset(col, row);
                if !explored.tile(at.q, at.r) {
                    blend(data, w, h, at, CLOUD, 0.86);
                }
            }
        }
    }
    let s = &session.state;
    let rivals: std::collections::HashSet<(i32, i32)> =
        s.foreign_tiles().iter().map(|t| (t.q, t.r)).collect();
    outline(data, (w, h), &rivals, RED);
    outline(data, (w, h), &s.territory.iter().copied().collect(), GOLD);
    if let Some((q, r)) = s.home {
        // the capital: a white 3x3 mark
        for dq in -1..=1 {
            for dr in -1..=1 {
                blend(
                    data,
                    w,
                    h,
                    AxialCoord::new(q + dq, r + dr),
                    [255, 255, 255],
                    1.0,
                );
            }
        }
    }
}

/// The minimap's rectangle in physical pixels: (centre, size).
fn node_rect(node: &ComputedNode, transform: &UiGlobalTransform) -> (Vec2, Vec2) {
    (transform.translation, node.size())
}

/// Press or drag on the minimap puts the camera over that spot.
#[allow(clippy::too_many_arguments)]
fn drag(
    mut map: ResMut<MiniMap>,
    mut open: ResMut<MapOpen>,
    mouse: Res<ButtonInput<MouseButton>>,
    touches: Res<Touches>,
    window: Query<&Window, With<PrimaryWindow>>,
    node: Query<(&ComputedNode, &UiGlobalTransform), With<MapNode>>,
    mut camera: Query<&mut Transform, With<Camera2d>>,
) {
    if std::env::var_os("TOL_SCREENSHOT").is_some() {
        return;
    }
    let (Ok(window), Ok((node, transform)), Ok(mut cam)) =
        (window.single(), node.single(), camera.single_mut())
    else {
        return;
    };
    let touch = touches.iter().next();
    let pos = touch
        .map(|t| t.position())
        .or_else(|| window.cursor_position());
    let started =
        mouse.just_pressed(MouseButton::Left) || touches.iter_just_pressed().next().is_some();
    let held = mouse.pressed(MouseButton::Left) || touch.is_some();
    // letting go after pressing on the map closes the card
    if map.dragged && !held {
        map.dragged = false;
        map.dragging = false;
        open.0 = false;
        return;
    }
    let Some(pos) = pos else {
        map.dragging = false;
        return;
    };
    let physical = pos * window.scale_factor();
    let (centre, size) = node_rect(node, transform);
    if size.x < 1.0 || size.y < 1.0 {
        map.dragging = false;
        return;
    }
    let frac = (physical - centre) / size + Vec2::splat(0.5);
    let inside = frac.x >= 0.0 && frac.x <= 1.0 && frac.y >= 0.0 && frac.y <= 1.0;
    if started {
        map.dragging = inside;
        map.dragged = inside;
    }
    if !held {
        map.dragging = false;
    }
    if !map.dragging {
        return;
    }
    let col = (frac.x.clamp(0.0, 1.0) * map.width as f32) as i32;
    let row = map.height - 1 - (frac.y.clamp(0.0, 1.0) * map.height as f32) as i32;
    let (x, y) = hex::hex_to_pixel(
        hex::from_offset(col.clamp(0, map.width - 1), row.clamp(0, map.height - 1)),
        HEX_SIZE,
    );
    cam.translation.x = x;
    cam.translation.y = y * GROUND_Y;
}

/// Show what the camera sees as a frame on the map.
fn place_frame(
    map: Res<MiniMap>,
    window: Query<&Window, With<PrimaryWindow>>,
    camera: Query<(&Transform, &Projection), With<Camera2d>>,
    mut frame: Query<&mut Node, With<ViewFrame>>,
) {
    let (Ok(window), Ok((cam, projection)), Ok(mut node)) =
        (window.single(), camera.single(), frame.single_mut())
    else {
        return;
    };
    let scale = match projection {
        Projection::Orthographic(o) => o.scale,
        _ => 1.0,
    };
    // tiles across and down in view
    let tile_w = HEX_SIZE * 3.0_f32.sqrt();
    let tile_h = HEX_SIZE * 1.5 * GROUND_Y;
    let (vw, vh) = (
        window.width() * scale / tile_w,
        window.height() * scale / tile_h,
    );
    let tile = hex::pixel_to_hex(cam.translation.x, cam.translation.y / GROUND_Y, HEX_SIZE);
    let (col, row) = hex::to_offset(tile);
    let (fw, fh) = (
        (vw / map.width as f32 * 100.0).clamp(4.0, 100.0),
        (vh / map.height as f32 * 100.0).clamp(3.0, 100.0),
    );
    let x = col as f32 / map.width as f32 * 100.0;
    let y = (map.height - 1 - row) as f32 / map.height as f32 * 100.0;
    node.width = Val::Percent(fw);
    node.height = Val::Percent(fh);
    node.left = Val::Percent((x - fw / 2.0).clamp(0.0, 100.0 - fw));
    node.top = Val::Percent((y - fh / 2.0).clamp(0.0, 100.0 - fh));
}
