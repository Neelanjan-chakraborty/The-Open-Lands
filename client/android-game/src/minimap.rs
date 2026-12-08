//! The minimap, bottom left: the whole world at one pixel per tile (terrain from the shared generator, painted a
//! few rows per frame), your land in gold, other players' land in red, your capital as a white dot, and a frame
//! showing what the camera sees. Press or drag on it to move the camera there.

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
    hud::{HudRect, Icons},
    ui::{Action, DIM, Tappable},
    world::WorldMap,
};

const SIZE: f32 = 156.0;
/// World rows painted per frame while the base map fills in.
const ROWS_PER_FRAME: i32 = 8;
/// The four resources every starter camp offers, in the colours of the legend.
const BLIP_COLOURS: [[u8; 3]; 4] = [
    [255, 215, 0],
    [200, 230, 255],
    [255, 80, 60],
    [190, 120, 50],
];
const GOLD: [u8; 3] = [240, 190, 70];
const RED: [u8; 3] = [214, 70, 60];

#[derive(Resource)]
struct MiniMap {
    image: Handle<Image>,
    width: i32,
    height: i32,
    /// Terrain colours, RGBA, row 0 at the top (north).
    base: Vec<u8>,
    /// The starter camps on land (offset coordinates): each has gold, stone, food and wood within reach.
    camps: Vec<(i32, i32)>,
    rows_done: i32,
    painted_revision: Option<u64>,
    painted_rows: i32,
    dragging: bool,
}

/// Whether the map is unfolded; the button below it always shows.
#[derive(Resource)]
pub struct MapOpen(pub bool);

#[derive(Component)]
struct MapFrame;
#[derive(Component)]
struct MapNode;
#[derive(Component)]
struct ViewFrame;

pub struct MiniMapPlugin;

impl Plugin for MiniMapPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(MapOpen(
            std::env::var_os("TOL_MAP").is_some() || crate::settings::Settings::load().minimap_open,
        ))
        .add_systems(
            Update,
            (
                setup
                    .run_if(resource_exists::<WorldMap>)
                    .run_if(not(resource_exists::<MiniMap>)),
                (fill_base, paint, show_hide, drag, place_frame)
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
        camps: tol_core::props::camp_centres(&world.config)
            .into_iter()
            .filter(|c| {
                worldgen::generate_tile(&world.config, *c).is_some_and(|g| g.terrain.is_claimable())
            })
            .map(hex::to_offset)
            .collect(),
        rows_done: 0,
        painted_revision: None,
        painted_rows: -1,
        dragging: false,
    });
    commands
        .spawn((
            HudRect,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(8.0),
                bottom: Val::Px(8.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(4.0),
                ..default()
            },
        ))
        .with_children(|root| {
            // the folded-out map
            root.spawn((
                MapFrame,
                Node {
                    padding: UiRect::all(Val::Px(4.0)),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(2.0),
                    ..default()
                },
                BackgroundColor(crate::ui::PANEL_BG),
            ))
            .with_children(|frame| {
                frame
                    .spawn((
                        MapNode,
                        ImageNode::new(handle),
                        Node {
                            width: Val::Px(SIZE),
                            height: Val::Px(SIZE),
                            overflow: Overflow::clip(),
                            ..default()
                        },
                    ))
                    .with_child((
                        ViewFrame,
                        Node {
                            position_type: PositionType::Absolute,
                            width: Val::Px(20.0),
                            height: Val::Px(12.0),
                            border: UiRect::all(Val::Px(1.5)),
                            ..default()
                        },
                        BorderColor::all(Color::WHITE),
                    ));
                // legend
                frame
                    .spawn(Node {
                        column_gap: Val::Px(6.0),
                        justify_content: JustifyContent::SpaceBetween,
                        ..default()
                    })
                    .with_children(|legend| {
                        for (k, name) in ["Gold", "Stone", "Food", "Wood"].into_iter().enumerate() {
                            let c = BLIP_COLOURS[k];
                            legend
                                .spawn(Node {
                                    column_gap: Val::Px(3.0),
                                    align_items: AlignItems::Center,
                                    ..default()
                                })
                                .with_children(|item| {
                                    item.spawn((
                                        Node {
                                            width: Val::Px(8.0),
                                            height: Val::Px(8.0),
                                            ..default()
                                        },
                                        BackgroundColor(Color::srgb_u8(c[0], c[1], c[2])),
                                    ));
                                    item.spawn((
                                        Text::new(name),
                                        TextFont::from_font_size(10.0),
                                        TextColor(DIM),
                                    ));
                                });
                        }
                    });
            });
            // the button that folds it in and out
            root.spawn((
                Tappable {
                    action: Action::ToggleMap,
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
            .with_child(icons.node("ui", "map"));
        });
}

/// Fold the map in or out.
fn show_hide(open: Res<MapOpen>, mut frame: Query<&mut Node, With<MapFrame>>) {
    if let Ok(mut node) = frame.single_mut() {
        let want = if open.0 { Display::Flex } else { Display::None };
        if node.display != want {
            node.display = want;
        }
    }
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

fn put(data: &mut [u8], width: i32, height: i32, coord: AxialCoord, rgb: [u8; 3]) {
    let (col, row) = hex::to_offset(coord);
    if col < 0 || row < 0 || col >= width || row >= height {
        return;
    }
    let o = (((height - 1 - row) * width + col) * 4) as usize;
    data[o..o + 3].copy_from_slice(&rgb);
}

/// Base terrain plus the ownership overlay, whenever either changed.
fn paint(mut map: ResMut<MiniMap>, session: Res<Session>, mut images: ResMut<Assets<Image>>) {
    let revision = session.state.revision;
    if map.painted_revision == Some(revision) && map.painted_rows == map.rows_done {
        return;
    }
    map.painted_revision = Some(revision);
    map.painted_rows = map.rows_done;
    let (w, h) = (map.width, map.height);
    let Some(mut image) = images.get_mut(&map.image) else {
        return;
    };
    let Some(data) = image.data.as_mut() else {
        return;
    };
    data.copy_from_slice(&map.base);
    // Camps: four small squares (gold, stone, food, wood) on a dark backdrop, so the places to go stand out.
    let camps = map.camps.clone();
    for (col, row) in camps {
        for dc in -4..=4_i32 {
            for dr in -4..=4_i32 {
                put(
                    data,
                    w,
                    h,
                    hex::from_offset(col + dc, row + dr),
                    [18, 18, 18],
                );
            }
        }
        for (k, (ox, oy)) in [(-2, -2), (1, -2), (-2, 1), (1, 1)].into_iter().enumerate() {
            for (dc, dr) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                put(
                    data,
                    w,
                    h,
                    hex::from_offset(col + ox + dc, row + oy + dr),
                    BLIP_COLOURS[k],
                );
            }
        }
    }
    let s = &session.state;
    for t in s.foreign_tiles() {
        put(data, w, h, AxialCoord::new(t.q, t.r), RED);
    }
    for &(q, r) in &s.territory {
        put(data, w, h, AxialCoord::new(q, r), GOLD);
    }
    if let Some((q, r)) = s.home {
        // the capital: a white 3x3 mark
        for dq in -1..=1 {
            for dr in -1..=1 {
                put(data, w, h, AxialCoord::new(q + dq, r + dr), [255, 255, 255]);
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
    let to_px = SIZE / map.width as f32;
    let (w, h) = ((vw * to_px).clamp(6.0, SIZE), (vh * to_px).clamp(4.0, SIZE));
    node.width = Val::Px(w);
    node.height = Val::Px(h);
    node.left = Val::Px((col as f32 * to_px - w / 2.0).clamp(0.0, SIZE - w));
    node.top = Val::Px(((map.height - 1 - row) as f32 * to_px - h / 2.0).clamp(0.0, SIZE - h));
}
