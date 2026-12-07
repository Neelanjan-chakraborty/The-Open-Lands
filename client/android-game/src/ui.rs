//! The game's interface (Phase VI), laid out for landscape: a resource bar along the top, tapping a tile to select
//! it, and a build panel as a side sheet on the right (a bottom sheet would eat the short screen height).
//!
//! Tap (or click) a tile: it is outlined and a panel offers the buildings you can raise there, with their costs.
//! Your own territory is outlined in gold. A drag still pans the camera; a press that starts on the bar or the panel
//! belongs to the interface and never moves the map.

use bevy::{prelude::*, window::PrimaryWindow};
use tol_config::EconomyConfig;
use tol_core::{
    hex,
    placement::{self, Blocked, TileInfo},
    worldgen,
};
use tol_model::{AxialCoord, BuildingKind, QueueKind, ResourceKind, TerrainType};
use tol_protocol::economy::{BuildingDto, QueueItemDto};

use crate::{
    api::{Api, ApiState, Command, Session},
    art::HEX_SIZE,
    world::WorldMap,
};

const BAR_H: f32 = 58.0;
/// Width of the build panel on the right edge.
const PANEL_W: f32 = 340.0;
/// A press that moves less than this (logical px) and ends within `TAP_SECS` is a tap.
const TAP_SLOP: f32 = 12.0;
const TAP_SECS: f32 = 0.45;

const INK: Color = Color::srgb(0.96, 0.92, 0.80);
const DIM: Color = Color::srgb(0.70, 0.66, 0.55);
const PANEL_BG: Color = Color::srgba(0.09, 0.075, 0.05, 0.88);
const BUTTON: Color = Color::srgb(0.30, 0.21, 0.12);
const BUTTON_OFF: Color = Color::srgba(0.30, 0.21, 0.12, 0.35);

#[derive(Resource, Default)]
pub struct Selected(pub Option<(i32, i32)>);

/// The building being placed: chosen in the panel, shown as a halo on the selected tile until confirmed.
#[derive(Resource, Default)]
struct Placing(Option<BuildingKind>);

/// True while a press that began on the interface is held; the camera ignores input then.
#[derive(Resource, Default)]
pub struct UiBlock(pub bool);

#[derive(Component)]
struct BarText;
#[derive(Component)]
struct StatusText;
#[derive(Component)]
struct PanelRoot;

/// What a tap on a button does.
#[derive(Clone, Copy)]
enum Action {
    /// Choose a building to place (shows its halo on the selected tile).
    Pick(BuildingKind),
    /// Order the chosen building on the selected tile.
    Place,
    Cancel,
    Collect,
}

/// A bar that follows a server countdown (construction), filled by `update_progress`.
#[derive(Component)]
struct ProgressFill {
    from: chrono::DateTime<chrono::Utc>,
    to: chrono::DateTime<chrono::Utc>,
}
#[derive(Component)]
struct ProgressLabel {
    from: chrono::DateTime<chrono::Utc>,
    to: chrono::DateTime<chrono::Utc>,
}

/// A button: tapping inside its rectangle runs `action` (when `enabled`). Hit-tested by hand in `pointer`.
#[derive(Component)]
struct Tappable {
    action: Action,
    enabled: bool,
}

pub struct UiPlugin;

impl Plugin for UiPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Selected>()
            .init_resource::<Placing>()
            .init_resource::<UiBlock>()
            .add_systems(Startup, setup)
            .add_systems(
                Update,
                (
                    pointer,
                    update_bar,
                    update_progress,
                    rebuild_panel,
                    draw_overlays,
                    dev_hooks,
                    hide_title_when_playing,
                ),
            );
    }
}

fn setup(mut commands: Commands, mut gizmo_config: ResMut<GizmoConfigStore>) {
    // Thicker marker lines: the halo and prisms must read at phone size.
    gizmo_config
        .config_mut::<DefaultGizmoConfigGroup>()
        .0
        .line
        .width = 3.0;
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(0.0),
                width: Val::Percent(100.0),
                height: Val::Px(BAR_H),
                padding: UiRect::axes(Val::Px(30.0), Val::Px(6.0)),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(PANEL_BG),
        ))
        .with_children(|bar| {
            bar.spawn(Node {
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(2.0),
                ..default()
            })
            .with_children(|left| {
                left.spawn((
                    BarText,
                    Text::new("..."),
                    TextFont::from_font_size(14.0),
                    TextColor(INK),
                ));
                left.spawn((
                    StatusText,
                    Text::new(""),
                    TextFont::from_font_size(13.0),
                    TextColor(DIM),
                ));
            });
            bar.spawn((
                Tappable {
                    action: Action::Collect,
                    enabled: true,
                },
                Node {
                    padding: UiRect::axes(Val::Px(18.0), Val::Px(10.0)),
                    ..default()
                },
                BackgroundColor(BUTTON),
            ))
            .with_child((
                Text::new("Collect"),
                TextFont::from_font_size(15.0),
                TextColor(INK),
            ));
        });
}

fn over_ui(pos: Vec2, window_width: f32, panel_open: bool) -> bool {
    pos.y < BAR_H || (panel_open && pos.x > window_width - PANEL_W)
}

/// Taps select tiles; presses that begin on the interface block the camera.
#[allow(clippy::too_many_arguments)]
fn pointer(
    time: Res<Time>,
    mouse: Res<ButtonInput<MouseButton>>,
    touches: Res<Touches>,
    window: Query<&Window, With<PrimaryWindow>>,
    camera: Query<(&Camera, &GlobalTransform), With<Camera2d>>,
    world: Res<WorldMap>,
    api: Res<Api>,
    buttons: Query<(&Tappable, &ComputedNode, &UiGlobalTransform)>,
    mut selected: ResMut<Selected>,
    mut placing: ResMut<Placing>,
    mut block: ResMut<UiBlock>,
    mut press: Local<Option<(Vec2, f32, bool)>>,
) {
    let (Ok(window), Ok((cam, cam_t))) = (window.single(), camera.single()) else {
        return;
    };
    // Scripted screenshot runs ignore stray pointer input, like the camera does.
    if std::env::var_os("TOL_SCREENSHOT").is_some() {
        return;
    }
    let panel_open = selected.0.is_some();
    let now = time.elapsed_secs();
    // The pointer of this frame: a touch if there is one, else the mouse.
    let touch = touches.iter().next();
    let pos = touch
        .map(|t| t.position())
        .or_else(|| window.cursor_position());
    let started =
        mouse.just_pressed(MouseButton::Left) || touches.iter_just_pressed().next().is_some();
    let released =
        mouse.just_released(MouseButton::Left) || touches.iter_just_released().next().is_some();
    let held = mouse.pressed(MouseButton::Left) || touch.is_some();

    if started && let Some(p) = pos {
        *press = Some((p, now, over_ui(p, window.width(), panel_open)));
    }
    block.0 = held && press.is_some_and(|(_, _, on_ui)| on_ui);
    if released && let Some((from, at, on_ui)) = press.take() {
        let end = touches
            .iter_just_released()
            .next()
            .map(|t| t.position())
            .or(pos)
            .unwrap_or(from);
        let tap = end.distance(from) < TAP_SLOP && now - at < TAP_SECS;
        if on_ui && tap {
            // A tap on the interface: run the button under the finger.
            let physical = end * window.scale_factor();
            for (button, node, transform) in &buttons {
                if button.enabled && node.contains_point(*transform, physical) {
                    match (button.action, selected.0) {
                        (Action::Collect, _) => api.send(Command::Collect),
                        (Action::Pick(kind), _) => placing.0 = Some(kind),
                        (Action::Cancel, _) => placing.0 = None,
                        (Action::Place, Some((q, r))) => {
                            if let Some(kind) = placing.0.take() {
                                api.send(Command::Build { kind, q, r });
                            }
                        }
                        _ => {}
                    }
                }
            }
        } else if !on_ui && tap {
            let Ok(point) = cam.viewport_to_world_2d(cam_t, end) else {
                return;
            };
            let tile = hex::pixel_to_hex(point.x, point.y, HEX_SIZE);
            selected.0 = worldgen::generate_tile(&world.config, tile).map(|_| (tile.q, tile.r));
            if selected.0.is_none() {
                placing.0 = None;
            }
        }
    }
}

fn resource_name(kind: ResourceKind) -> &'static str {
    match kind {
        ResourceKind::Food => "Food",
        ResourceKind::Wood => "Wood",
        ResourceKind::Stone => "Stone",
        ResourceKind::Gold => "Gold",
    }
}

fn update_bar(
    session: Res<Session>,
    mut bar: Query<&mut Text, (With<BarText>, Without<StatusText>)>,
    mut status: Query<&mut Text, (With<StatusText>, Without<BarText>)>,
) {
    let s = &session.state;
    if let Ok(mut text) = bar.single_mut() {
        text.0 = match &s.economy {
            Some(e) => {
                let stocks: Vec<String> = e
                    .resources
                    .iter()
                    .map(|r| {
                        if r.production_per_hour != 0 {
                            format!(
                                "{} {} {:+}/h",
                                resource_name(r.resource),
                                r.amount,
                                r.production_per_hour
                            )
                        } else {
                            format!("{} {}", resource_name(r.resource), r.amount)
                        }
                    })
                    .collect();
                if e.queue.is_empty() {
                    stocks.join("   ")
                } else {
                    format!("{}   Queue {}", stocks.join("   "), e.queue.len())
                }
            }
            None => "waiting for the server...".to_owned(),
        };
    }
    if let Ok(mut text) = status.single_mut() {
        text.0 = s
            .message
            .clone()
            .unwrap_or_else(|| format!("{} - {}", s.username, s.status));
    }
}

fn terrain_name(terrain: TerrainType) -> &'static str {
    match terrain {
        TerrainType::Plains => "Plains",
        TerrainType::Forest => "Forest",
        TerrainType::Mountains => "Mountains",
        TerrainType::Hills => "Hills",
        TerrainType::Desert => "Desert",
        TerrainType::River => "River",
        TerrainType::Lake => "Lake",
        TerrainType::Swamp => "Swamp",
        TerrainType::FertileLand => "Fertile land",
        TerrainType::CoastalLand => "Coast",
    }
}

fn kind_name(kind: BuildingKind) -> &'static str {
    match kind {
        BuildingKind::Farm => "Farm",
        BuildingKind::Lumberyard => "Lumberyard",
        BuildingKind::Quarry => "Quarry",
        BuildingKind::Market => "Market",
        BuildingKind::House => "House",
        BuildingKind::Storehouse => "Storehouse",
        BuildingKind::Outpost => "Outpost",
    }
}

fn cost_label(config: &EconomyConfig, kind: BuildingKind) -> String {
    let Some(level) = config.building_level(kind, 1) else {
        return String::new();
    };
    let c = &level.cost;
    // Short, one line: 60w 20s (food, wood, stone, gold).
    [("f", c.food), ("w", c.wood), ("s", c.stone), ("g", c.gold)]
        .iter()
        .filter(|(_, v)| *v > 0)
        .map(|(n, v)| format!("{v}{n}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// What stands on a tile (a building's footprint covers several tiles).
enum Here<'a> {
    Nothing,
    Capital,
    Built(&'a BuildingDto, Option<&'a QueueItemDto>),
    Constructing(&'a QueueItemDto),
}

fn what_is_at<'a>(s: &'a ApiState, tile: (i32, i32)) -> Here<'a> {
    let at = AxialCoord::new(tile.0, tile.1);
    if s.home == Some(tile) {
        return Here::Capital;
    }
    let Some(e) = &s.economy else {
        return Here::Nothing;
    };
    for b in &e.buildings {
        if placement::footprint(b.kind, AxialCoord::new(b.q, b.r)).contains(&at) {
            let upgrade = e.queue.iter().find(|i| i.building_id == Some(b.id));
            return Here::Built(b, upgrade);
        }
    }
    for i in &e.queue {
        if let (QueueKind::Build, Some(kind), Some(q), Some(r)) =
            (i.kind, i.building_kind, i.q, i.r)
            && placement::footprint(kind, AxialCoord::new(q, r)).contains(&at)
        {
            return Here::Constructing(i);
        }
    }
    Here::Nothing
}

/// Judge placing `kind` anchored on `anchor` with the same rule the server enforces.
fn evaluate(
    kind: BuildingKind,
    anchor: (i32, i32),
    s: &ApiState,
    world: &WorldMap,
) -> Vec<(AxialCoord, Option<Blocked>)> {
    let mut others: Vec<(BuildingKind, AxialCoord)> = Vec::new();
    if let Some(e) = &s.economy {
        others.extend(
            e.buildings
                .iter()
                .map(|b| (b.kind, AxialCoord::new(b.q, b.r))),
        );
        others.extend(e.queue.iter().filter_map(|i| {
            (i.kind == QueueKind::Build)
                .then(|| Some((i.building_kind?, AxialCoord::new(i.q?, i.r?))))
                .flatten()
        }));
    }
    let capital = s
        .home
        .map_or(AxialCoord::new(i32::MIN, 0), |(q, r)| AxialCoord::new(q, r));
    placement::check(
        kind,
        AxialCoord::new(anchor.0, anchor.1),
        |c| {
            let generated = worldgen::generate_tile(&world.config, c)?;
            Some(TileInfo {
                owned: s.territory.contains(&(c.q, c.r)),
                terrain: generated.terrain,
            })
        },
        &others,
        capital,
    )
}

fn spawn_progress(
    p: &mut ChildSpawnerCommands,
    verb: &str,
    from: chrono::DateTime<chrono::Utc>,
    to: chrono::DateTime<chrono::Utc>,
    colour: Color,
) {
    p.spawn((
        ProgressLabel { from, to },
        Text::new(verb),
        TextFont::from_font_size(14.0),
        TextColor(INK),
    ));
    p.spawn((
        Node {
            width: Val::Percent(100.0),
            height: Val::Px(16.0),
            ..default()
        },
        BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.5)),
    ))
    .with_children(|bar| {
        bar.spawn((
            ProgressFill { from, to },
            Node {
                width: Val::Percent(0.0),
                height: Val::Percent(100.0),
                ..default()
            },
            BackgroundColor(colour),
        ));
    });
}

fn text_line(p: &mut ChildSpawnerCommands, text: impl Into<String>, size: f32, colour: Color) {
    p.spawn((
        Text::new(text.into()),
        TextFont::from_font_size(size),
        TextColor(colour),
    ));
}

fn button(
    p: &mut ChildSpawnerCommands,
    action: Action,
    enabled: bool,
    title: &str,
    sub: Option<String>,
    width: Val,
) {
    p.spawn((
        Tappable { action, enabled },
        Node {
            width,
            flex_direction: FlexDirection::Column,
            padding: UiRect::axes(Val::Px(10.0), Val::Px(5.0)),
            ..default()
        },
        BackgroundColor(if enabled { BUTTON } else { BUTTON_OFF }),
    ))
    .with_children(|b| {
        text_line(b, title, 16.0, INK);
        if let Some(sub) = sub {
            text_line(b, sub, 13.0, DIM);
        }
    });
}

/// What the panel was last built for: the selected tile, the building being placed, the data revision.
type PanelKey = (Option<(i32, i32)>, Option<BuildingKind>, u64);

/// The side panel: inspect a building (construction progress, or health once built), or place a new one.
#[allow(clippy::too_many_arguments)]
fn rebuild_panel(
    mut commands: Commands,
    selected: Res<Selected>,
    placing: Res<Placing>,
    session: Res<Session>,
    world: Res<WorldMap>,
    panel: Query<Entity, With<PanelRoot>>,
    mut last: Local<PanelKey>,
) {
    let key = (selected.0, placing.0, session.state.revision);
    if *last == key {
        return;
    }
    *last = key;
    for e in &panel {
        commands.entity(e).despawn();
    }
    let Some((q, r)) = selected.0 else {
        return;
    };
    let s = &session.state;
    let terrain = worldgen::generate_tile(&world.config, AxialCoord::new(q, r))
        .map_or("Unknown", |t| terrain_name(t.terrain));
    let mine = s.territory.contains(&(q, r));
    let here = what_is_at(s, (q, r));
    let config = EconomyConfig::default();
    let root = commands
        .spawn((
            PanelRoot,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(BAR_H),
                right: Val::Px(0.0),
                bottom: Val::Px(0.0),
                width: Val::Px(PANEL_W),
                padding: UiRect::all(Val::Px(10.0)),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(6.0),
                ..default()
            },
            BackgroundColor(PANEL_BG),
        ))
        .id();
    commands.entity(root).with_children(|p| {
        text_line(
            p,
            format!(
                "{terrain}  ({q}, {r}){}",
                if mine { "  - yours" } else { "" }
            ),
            18.0,
            INK,
        );
        // Placing a building takes over the panel: verdict first, then the buttons.
        if let Some(kind) = placing.0 {
            let verdict = evaluate(kind, (q, r), s, &world);
            let blocked = placement::first_block(&verdict);
            let (note, colour) = match blocked {
                None => (
                    format!(
                        "{} fits here ({} tiles, with a gap around it).",
                        kind_name(kind),
                        verdict.len()
                    ),
                    Color::srgb(0.55, 0.95, 0.55),
                ),
                Some(why) => (
                    format!("Cannot place a {} here: {}.", kind_name(kind), why.reason()),
                    Color::srgb(1.0, 0.5, 0.45),
                ),
            };
            text_line(p, note, 14.0, colour);
            text_line(p, format!("Cost: {}", cost_label(&config, kind)), 13.0, DIM);
            p.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|row| {
                button(
                    row,
                    Action::Place,
                    blocked.is_none(),
                    "Place here",
                    None,
                    Val::Percent(48.0),
                );
                button(
                    row,
                    Action::Cancel,
                    true,
                    "Cancel",
                    None,
                    Val::Percent(48.0),
                );
            });
            text_line(p, "Tap another tile to move it.", 13.0, DIM);
            return;
        }
        match here {
            Here::Capital => {
                let level = s.economy.as_ref().map_or(1, |e| e.settlement_level);
                text_line(p, format!("Town hall - level {level}"), 16.0, INK);
                text_line(p, "Health 100%", 14.0, DIM);
            }
            Here::Built(b, upgrade) => {
                text_line(
                    p,
                    format!("{} - level {}", kind_name(b.kind), b.level),
                    16.0,
                    INK,
                );
                if let Some(i) = upgrade {
                    spawn_progress(
                        p,
                        "Upgrading",
                        i.started_at,
                        i.completes_at,
                        Color::srgb(0.9, 0.7, 0.25),
                    );
                }
                let health = if b.damaged { 50 } else { 100 };
                text_line(p, format!("Health {health}%"), 14.0, DIM);
                p.spawn((
                    Node {
                        width: Val::Percent(100.0),
                        height: Val::Px(14.0),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.5)),
                ))
                .with_children(|bar| {
                    bar.spawn((
                        Node {
                            width: Val::Percent(health as f32),
                            height: Val::Percent(100.0),
                            ..default()
                        },
                        BackgroundColor(if b.damaged {
                            Color::srgb(0.85, 0.55, 0.2)
                        } else {
                            Color::srgb(0.35, 0.8, 0.35)
                        }),
                    ));
                });
                if b.damaged {
                    text_line(p, "Damaged: it produces less until repaired.", 13.0, DIM);
                }
            }
            Here::Constructing(i) => {
                let name = i.building_kind.map_or("Building", kind_name);
                text_line(p, format!("{name} - under construction"), 16.0, INK);
                spawn_progress(
                    p,
                    "Building",
                    i.started_at,
                    i.completes_at,
                    Color::srgb(0.9, 0.7, 0.25),
                );
                text_line(p, "A worker is on the way.", 13.0, DIM);
            }
            Here::Nothing => {
                if !mine {
                    text_line(
                        p,
                        "Not your land: claim it from your territory's edge first.",
                        14.0,
                        DIM,
                    );
                    return;
                }
                text_line(
                    p,
                    "Pick a building  (f food, w wood, s stone, g gold):",
                    14.0,
                    DIM,
                );
                p.spawn(Node {
                    flex_wrap: FlexWrap::Wrap,
                    column_gap: Val::Px(8.0),
                    row_gap: Val::Px(8.0),
                    ..default()
                })
                .with_children(|grid| {
                    for kind in BuildingKind::ALL {
                        let size = if placement::radius(kind) > 0 {
                            " (large)"
                        } else {
                            ""
                        };
                        button(
                            grid,
                            Action::Pick(kind),
                            true,
                            &format!("{}{size}", kind_name(kind)),
                            Some(cost_label(&config, kind)),
                            Val::Percent(48.0),
                        );
                    }
                });
            }
        }
    });
}

/// Fill the construction bars and their countdown from the server's clock.
fn update_progress(
    session: Res<Session>,
    mut fills: Query<(&ProgressFill, &mut Node)>,
    mut labels: Query<(&ProgressLabel, &mut Text)>,
) {
    let now = session.state.server_now();
    let fraction = |from: chrono::DateTime<chrono::Utc>, to: chrono::DateTime<chrono::Utc>| {
        let total = (to - from).num_milliseconds().max(1) as f32;
        (((now - from).num_milliseconds() as f32) / total).clamp(0.0, 1.0)
    };
    for (fill, mut node) in &mut fills {
        node.width = Val::Percent(fraction(fill.from, fill.to) * 100.0);
    }
    for (label, mut text) in &mut labels {
        let left = (label.to - now).num_seconds().max(0);
        text.0 = format!(
            "{}%  -  {}:{:02} left",
            (fraction(label.from, label.to) * 100.0) as i32,
            left / 60,
            left % 60
        );
    }
}

fn hex_ring(centre: Vec2, radius: f32) -> [Vec2; 7] {
    std::array::from_fn(|k| {
        let a = std::f32::consts::FRAC_PI_6 + std::f32::consts::FRAC_PI_3 * (k % 6) as f32;
        centre + Vec2::new(a.cos(), a.sin()) * radius
    })
}

/// A hex drawn as a glowing prism so it reads as a volume standing on the ground in the oblique view: the
/// ground ring, a lifted top ring, and posts on the corners that are not shared with another prism of the set.
fn draw_prism(
    gizmos: &mut Gizmos,
    centre: Vec2,
    all: &[Vec2],
    height: f32,
    colour: (f32, f32, f32),
    alpha: f32,
) {
    let (r, g, b) = colour;
    let at = |a: f32| Color::srgba(r, g, b, (a * alpha).clamp(0.0, 1.0));
    let lift = Vec2::new(0.0, height);
    let ground = hex_ring(centre, HEX_SIZE * 0.97);
    gizmos.linestrip_2d(ground, at(0.9));
    gizmos.linestrip_2d(hex_ring(centre, HEX_SIZE * 0.80), at(0.35));
    gizmos.linestrip_2d(hex_ring(centre, HEX_SIZE * 0.62), at(0.18));
    let top = hex_ring(centre + lift, HEX_SIZE * 0.97);
    gizmos.linestrip_2d(top, at(0.75));
    gizmos.linestrip_2d(hex_ring(centre + lift * 0.5, HEX_SIZE * 0.97), at(0.25));
    for corner in ground.into_iter().take(6) {
        let shared = all
            .iter()
            .filter(|c| c.distance(corner) < HEX_SIZE * 1.02)
            .count();
        if shared < 3 {
            gizmos.line_2d(corner, corner + lift, at(0.7));
        }
    }
}

fn draw_overlays(
    mut gizmos: Gizmos,
    time: Res<Time>,
    selected: Res<Selected>,
    placing: Res<Placing>,
    session: Res<Session>,
    world: Res<WorldMap>,
) {
    let gold = Color::srgba(0.98, 0.80, 0.30, 0.55);
    for &(q, r) in &session.state.territory {
        let (x, y) = hex::hex_to_pixel(AxialCoord::new(q, r), HEX_SIZE);
        gizmos.linestrip_2d(hex_ring(Vec2::new(x, y), HEX_SIZE * 0.96), gold);
    }
    let Some((q, r)) = selected.0 else {
        return;
    };
    let centre_of = |c: AxialCoord| {
        let (x, y) = hex::hex_to_pixel(c, HEX_SIZE);
        Vec2::new(x, y)
    };
    let Some(kind) = placing.0 else {
        let c = centre_of(AxialCoord::new(q, r));
        draw_prism(&mut gizmos, c, &[c], HEX_SIZE * 0.35, (1.0, 1.0, 1.0), 1.0);
        return;
    };
    // The footprint volume: green where it fits, red on every tile that blocks it, softly pulsing.
    let verdict = evaluate(kind, (q, r), &session.state, &world);
    let all_ok = placement::first_block(&verdict).is_none();
    let pulse = 0.8 + 0.2 * (time.elapsed_secs() * 3.0).sin();
    let centres: Vec<Vec2> = verdict.iter().map(|(c, _)| centre_of(*c)).collect();
    for ((_, blocked), centre) in verdict.iter().zip(&centres) {
        let colour = match (blocked, all_ok) {
            (Some(_), _) => (0.95, 0.25, 0.22),
            (None, true) => (0.30, 0.90, 0.35),
            (None, false) => (0.55, 0.75, 0.50),
        };
        draw_prism(
            &mut gizmos,
            *centre,
            &centres,
            HEX_SIZE * 0.75,
            colour,
            pulse,
        );
    }
}

/// Once signed in the title card goes (it is only there while connecting).
fn hide_title_when_playing(
    session: Res<Session>,
    mut commands: Commands,
    title: Query<Entity, With<crate::TitleUi>>,
) {
    if session.state.signed_in {
        for e in &title {
            commands.entity(e).despawn();
        }
    }
}

/// Dev hooks for checking the loop without a pointer: `TOL_SELECT=q,r` selects a tile once signed in, and
/// `TOL_AUTOBUILD=farm` (a kind name) then orders that building on it.
fn dev_hooks(
    session: Res<Session>,
    api: Res<Api>,
    mut selected: ResMut<Selected>,
    mut placing: ResMut<Placing>,
    mut step: Local<u8>,
) {
    if *step >= 2 || !session.state.signed_in || session.state.economy.is_none() {
        return;
    }
    let Some(tile) = std::env::var("TOL_SELECT").ok().and_then(|v| {
        let n: Vec<i32> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
        (n.len() == 2).then(|| (n[0], n[1]))
    }) else {
        *step = 2;
        return;
    };
    if *step == 0 {
        selected.0 = Some(tile);
        *step = 1;
        return;
    }
    *step = 2;
    if let Ok(name) = std::env::var("TOL_ARM")
        && let Some(kind) = BuildingKind::ALL
            .iter()
            .find(|k| kind_name(**k).eq_ignore_ascii_case(&name))
    {
        placing.0 = Some(*kind);
    }
    if let Ok(name) = std::env::var("TOL_AUTOBUILD")
        && let Some(kind) = BuildingKind::ALL
            .iter()
            .find(|k| kind_name(**k).eq_ignore_ascii_case(&name))
    {
        api.send(Command::Build {
            kind: *kind,
            q: tile.0,
            r: tile.1,
        });
    }
}
