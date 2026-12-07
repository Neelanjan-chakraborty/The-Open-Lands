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
use tol_model::{
    ArmyId, ArmyStatus, AxialCoord, BuildingKind, QueueKind, ResourceKind, TerrainType, Troops,
    UnitKind,
};
use tol_protocol::economy::{BuildingDto, QueueItemDto};

use crate::{
    api::{Api, ApiState, Command, Session},
    art::{GROUND_Y, HEX_SIZE},
    world::{WorldMap, tile_pos},
};

const BAR_H: f32 = 58.0;
/// Width of the build panel on the right edge.
const PANEL_W: f32 = 340.0;
/// A press that moves less than this (logical px) and ends within `TAP_SECS` is a tap.
const TAP_SLOP: f32 = 12.0;
const TAP_SECS: f32 = 0.45;
/// Troops trained per recruit tap.
const RECRUIT_SQUAD: i32 = 5;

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

/// Whether the world panel (ranking, chat, alliance offers) is open on the left.
#[derive(Resource, Default)]
struct WorldPanel(bool);

#[derive(Component)]
struct WorldRoot;

/// A tree, rock, bush or ore the player tapped: (tile, index in the tile, what it is).
#[derive(Resource, Default)]
struct SelectedProp(Option<(i32, i32, u8, &'static tol_core::props::PropDef)>);

/// Whether the build menu (the list of buildings to place) is open in the side panel.
#[derive(Resource, Default)]
struct BuildMenu(bool);

/// The army being sent somewhere: tap a destination tile to preview the march.
#[derive(Resource, Default)]
struct Marching(Option<ArmyId>);

/// True while a press that began on the interface is held; the camera ignores input then.
#[derive(Resource, Default)]
pub struct UiBlock(pub bool);

/// Marks a drawn building with the tile it is anchored on, so selecting any tile of its footprint outlines it.
#[derive(Component)]
pub struct BuildingAt {
    pub kind: BuildingKind,
    pub q: i32,
    pub r: i32,
}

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
    /// Claim the selected free tile.
    Claim,
    /// Choose an army to send somewhere.
    PickArmy(ArmyId),
    /// Confirm the march to the selected tile.
    March,
    /// Train a squad of this unit.
    Recruit(UnitKind),
    Collect,
    /// Open or close the world panel.
    ToggleWorld,
    /// Open the build menu.
    OpenBuild,
    /// Harvest the selected prop.
    Harvest,
    /// Say a canned line in the world chat.
    Say(&'static str),
    /// Accept an alliance offer.
    AcceptOffer(uuid::Uuid),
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
            .init_resource::<Marching>()
            .init_resource::<BuildMenu>()
            .init_resource::<SelectedProp>()
            .insert_resource(WorldPanel(std::env::var_os("TOL_WORLD").is_some()))
            .init_resource::<UiBlock>()
            .add_systems(Startup, setup)
            .add_systems(
                Update,
                (
                    pointer,
                    update_bar,
                    update_progress,
                    outline_selected,
                    placement_ghost,
                    hide_depleted,
                    dev_prop_hook,
                    rebuild_panel,
                    rebuild_world_panel,
                    draw_overlays,
                    dev_hooks,
                    dev_army_hooks,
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
        .width = 2.0;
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
            bar.spawn(Node {
                column_gap: Val::Px(10.0),
                ..default()
            })
            .with_children(|buttons| {
                for (action, label) in [
                    (Action::OpenBuild, "Build"),
                    (Action::ToggleWorld, "World"),
                    (Action::Collect, "Collect"),
                ] {
                    buttons
                        .spawn((
                            Tappable {
                                action,
                                enabled: true,
                            },
                            Node {
                                padding: UiRect::axes(Val::Px(18.0), Val::Px(10.0)),
                                ..default()
                            },
                            BackgroundColor(BUTTON),
                        ))
                        .with_child((
                            Text::new(label),
                            TextFont::from_font_size(15.0),
                            TextColor(INK),
                        ));
                }
            });
        });
}

fn over_ui(pos: Vec2, window_width: f32, panel_open: bool, world_open: bool) -> bool {
    pos.y < BAR_H
        || (panel_open && pos.x > window_width - PANEL_W)
        || (world_open && pos.x < PANEL_W)
}

/// The interface modes a tap can change, bundled to keep `pointer` within Bevy's parameter limit.
#[derive(bevy::ecs::system::SystemParam)]
struct Modes<'w> {
    placing: ResMut<'w, Placing>,
    marching: ResMut<'w, Marching>,
    world_panel: ResMut<'w, WorldPanel>,
    menu: ResMut<'w, BuildMenu>,
    sel_prop: ResMut<'w, SelectedProp>,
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
    mut modes: Modes,
    props: Query<(&crate::art::Prop, &Visibility)>,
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
    let panel_open = selected.0.is_some() || modes.menu.0 || modes.placing.0.is_some();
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
        *press = Some((
            p,
            now,
            over_ui(p, window.width(), panel_open, modes.world_panel.0),
        ));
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
                        (Action::ToggleWorld, _) => modes.world_panel.0 = !modes.world_panel.0,
                        (Action::Say(line), _) => api.send(Command::Say {
                            body: line.to_string(),
                        }),
                        (Action::AcceptOffer(id), _) => api.send(Command::AcceptOffer { id }),
                        (Action::Pick(kind), _) => {
                            modes.marching.0 = None;
                            modes.menu.0 = false;
                            modes.placing.0 = Some(kind);
                        }
                        (Action::Harvest, _) => {
                            if let Some((q, r, prop, _)) = modes.sel_prop.0.take() {
                                api.send(Command::Harvest { q, r, prop });
                            }
                        }
                        (Action::OpenBuild, _) => {
                            modes.marching.0 = None;
                            modes.placing.0 = None;
                            modes.menu.0 = true;
                        }
                        (Action::Cancel, _) => {
                            modes.placing.0 = None;
                            modes.marching.0 = None;
                            modes.menu.0 = false;
                        }
                        (Action::PickArmy(id), _) => {
                            modes.placing.0 = None;
                            modes.marching.0 = Some(id);
                        }
                        (Action::March, Some((q, r))) => {
                            if let Some(id) = modes.marching.0.take() {
                                api.send(Command::March { id, q, r });
                            }
                        }
                        (Action::Recruit(kind), _) => {
                            let mut troops = Troops::default();
                            match kind {
                                UnitKind::Spearman => troops.spearmen = RECRUIT_SQUAD,
                                UnitKind::Archer => troops.archers = RECRUIT_SQUAD,
                                UnitKind::Cavalry => troops.cavalry = RECRUIT_SQUAD,
                            }
                            api.send(Command::Recruit { troops });
                        }
                        (Action::Claim, Some((q, r))) => api.send(Command::Claim { q, r }),
                        (Action::Place, Some((q, r))) => {
                            if let Some(kind) = modes.placing.0.take() {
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
            // A tap on a harvestable tree, rock or ore picks that prop (placing or marching takes taps first).
            modes.sel_prop.0 = None;
            if modes.placing.0.is_none() && modes.marching.0.is_none() {
                let hit = props
                    .iter()
                    .filter(|(_, v)| **v != Visibility::Hidden)
                    .filter(|(p, _)| tol_core::props::yield_of(p.def.class).is_some())
                    .filter(|(p, _)| {
                        let centre = p.pos + Vec2::new(0.0, p.height * 0.45);
                        let half = Vec2::new(p.radius * 1.4 + 5.0, p.height * 0.5 + 3.0);
                        let d = (point - centre).abs() / half;
                        d.length_squared() <= 1.0
                    })
                    .min_by(|(a, _), (b, _)| {
                        a.pos.distance(point).total_cmp(&b.pos.distance(point))
                    })
                    .map(|(p, _)| (p.tile.0, p.tile.1, p.index, p.def));
                if let Some(found) = hit {
                    modes.sel_prop.0 = Some(found);
                    selected.0 = Some((found.0, found.1));
                    return;
                }
            }
            let tile = hex::pixel_to_hex(point.x, point.y / GROUND_Y, HEX_SIZE);
            selected.0 = worldgen::generate_tile(&world.config, tile).map(|_| (tile.q, tile.r));
            if selected.0.is_none() {
                modes.placing.0 = None;
            }
        }
    }
}

/// "trees/maple_autumn" -> "Maple autumn".
fn prop_name(key: &str) -> String {
    let name = key.rsplit('/').next().unwrap_or(key).replace('_', " ");
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |c| {
        c.to_uppercase().collect::<String>() + chars.as_str()
    })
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

fn unit_name(kind: UnitKind) -> &'static str {
    match kind {
        UnitKind::Spearman => "spearmen",
        UnitKind::Archer => "archers",
        UnitKind::Cavalry => "cavalry",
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
        BuildingKind::Barracks => "Barracks",
        BuildingKind::ArcheryRange => "Archery Range",
        BuildingKind::Stable => "Stable",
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

/// Why a tile cannot be claimed, or its gold cost. Mirrors the server's checks the client can know: the server
/// still decides (it also knows other players' land and protection).
fn claim_view(s: &ApiState, world: &WorldMap, tile: (i32, i32)) -> Result<i64, &'static str> {
    let at = AxialCoord::new(tile.0, tile.1);
    if s.territory.contains(&tile) {
        return Err("already yours");
    }
    if s.foreign_tiles().iter().any(|t| (t.q, t.r) == tile) {
        return Err("another player holds it");
    }
    let generated = worldgen::generate_tile(&world.config, at).ok_or("outside the map")?;
    if !generated.terrain.is_claimable() {
        return Err("water cannot be claimed");
    }
    if !hex::neighbors(at)
        .iter()
        .any(|n| s.territory.contains(&(n.q, n.r)))
    {
        return Err("claim land next to your territory");
    }
    let bonus = s.economy.as_ref().map_or(0, |e| e.supply_bonus);
    let distance = s
        .home
        .map_or(0, |(q, r)| hex::distance(at, AxialCoord::new(q, r)));
    if distance > tol_core::rules::max_supply_distance(bonus) {
        return Err("too far from your supply");
    }
    Ok(tol_core::rules::claim_cost((distance - 1).max(0)))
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

/// The empty right-hand panel that every tile, building and army view fills in.
fn spawn_panel_root(commands: &mut Commands) -> Entity {
    commands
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
        .id()
}

/// The buildings you can choose to place, with their costs.
fn build_grid(p: &mut ChildSpawnerCommands, config: &EconomyConfig) {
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
                Some(cost_label(config, kind)),
                Val::Percent(48.0),
            );
        }
    });
}

/// What the panel was last built for: the selected tile, the building being placed, the data revision.
type PanelKey = (
    Option<(i32, i32)>,
    Option<BuildingKind>,
    Option<ArmyId>,
    u64,
    bool,
    Option<(i32, i32, u8)>,
);

/// The side panel: inspect a building (construction progress, or health once built), or place a new one.
#[allow(clippy::too_many_arguments)]
fn rebuild_panel(
    mut commands: Commands,
    selected: Res<Selected>,
    placing: Res<Placing>,
    marching: Res<Marching>,
    menu: Res<BuildMenu>,
    sel_prop: Res<SelectedProp>,
    session: Res<Session>,
    world: Res<WorldMap>,
    panel: Query<Entity, With<PanelRoot>>,
    mut last: Local<PanelKey>,
) {
    let key = (
        selected.0,
        placing.0,
        marching.0,
        session.state.revision,
        menu.0,
        sel_prop.0.map(|(q, r, i, _)| (q, r, i)),
    );
    if *last == key {
        return;
    }
    *last = key;
    for e in &panel {
        commands.entity(e).despawn();
    }
    // The build menu, or the prompt to tap the map once a building is chosen, take the panel before any tile.
    if menu.0 || (selected.0.is_none() && placing.0.is_some()) {
        let config = EconomyConfig::default();
        let root = spawn_panel_root(&mut commands);
        commands.entity(root).with_children(|p| {
            if menu.0 {
                text_line(p, "Build  (f food, w wood, s stone, g gold)", 16.0, INK);
                build_grid(p, &config);
                button(p, Action::Cancel, true, "Close", None, Val::Percent(100.0));
            } else if let Some(kind) = placing.0 {
                text_line(p, format!("Placing a {}", kind_name(kind)), 16.0, INK);
                text_line(p, "Tap the map to put its halo there.", 14.0, DIM);
                text_line(p, format!("Cost: {}", cost_label(&config, kind)), 13.0, DIM);
                button(p, Action::Cancel, true, "Cancel", None, Val::Percent(100.0));
            }
        });
        return;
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
    let root = spawn_panel_root(&mut commands);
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
        if let Some(id) = marching.0 {
            let Some(army) = s.armies.iter().find(|a| a.id == id) else {
                text_line(p, "That army is gone.", 14.0, DIM);
                button(p, Action::Cancel, true, "Cancel", None, Val::Percent(100.0));
                return;
            };
            text_line(p, format!("Send {} to ({q}, {r})", army.name), 14.0, INK);
            let plan = march_plan(army, (q, r), &world);
            match &plan {
                Ok((tiles, seconds)) => text_line(
                    p,
                    format!(
                        "{} tiles, about {}:{:02}",
                        tiles.len(),
                        seconds / 60,
                        seconds % 60
                    ),
                    14.0,
                    Color::srgb(0.55, 0.95, 0.55),
                ),
                Err(why) => text_line(
                    p,
                    format!("Cannot march: {why}."),
                    14.0,
                    Color::srgb(1.0, 0.5, 0.45),
                ),
            }
            p.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|row| {
                button(
                    row,
                    Action::March,
                    plan.is_ok(),
                    "March here",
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
            text_line(p, "Tap another tile to change the destination.", 13.0, DIM);
            return;
        }
        if let Some(kind) = placing.0 {
            let verdict = evaluate(kind, (q, r), s, &world);
            let blocked = placement::first_block(&verdict);
            let (note, colour) = match blocked {
                None => (
                    format!(
                        "{} fits here ({} tile{}).",
                        kind_name(kind),
                        verdict.len(),
                        if verdict.len() == 1 { "" } else { "s" }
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
        // A tapped tree, rock, bush or ore: name it and offer to harvest it.
        if let Some((pq, pr, index, def)) = sel_prop.0
            && let Some(reward) = tol_core::props::yield_of(def.class)
        {
            let name = prop_name(def.key);
            text_line(p, name.clone(), 16.0, INK);
            let gone = s
                .depleted
                .iter()
                .any(|d| (d.q, d.r, d.prop) == (pq, pr, index) && d.respawn_at > s.server_now());
            if !mine {
                text_line(p, "Claim this land first to gather from it.", 13.0, DIM);
            } else if gone {
                text_line(p, "Already gathered; it will grow back.", 13.0, DIM);
            } else {
                button(
                    p,
                    Action::Harvest,
                    true,
                    &format!("{} {}", reward.verb, name.to_lowercase()),
                    Some(format!(
                        "+{} {}",
                        reward.amount,
                        resource_name(reward.resource).to_lowercase()
                    )),
                    Val::Percent(100.0),
                );
            }
        }
        // Someone else's land and armies.
        if let Some(t) = s.foreign_tiles().into_iter().find(|t| (t.q, t.r) == (q, r)) {
            text_line(
                p,
                if t.tile_class == "homeland" {
                    "Another player's homeland."
                } else {
                    "Another player's land."
                },
                14.0,
                Color::srgb(1.0, 0.55, 0.5),
            );
        }
        for army in s
            .foreign_armies()
            .into_iter()
            .filter(|a| (a.q, a.r) == (q, r))
        {
            let t = &army.troops;
            text_line(
                p,
                format!(
                    "Foreign army ({} spear, {} archer, {} cav), {}",
                    t.spearmen, t.archers, t.cavalry, army.status
                ),
                14.0,
                Color::srgb(1.0, 0.55, 0.5),
            );
        }
        // Armies standing on this tile.
        for army in s.armies.iter().filter(|a| (a.q, a.r) == (q, r)) {
            let t = &army.troops;
            text_line(
                p,
                format!(
                    "{}  ({} spear, {} archer, {} cav)",
                    army.name, t.spearmen, t.archers, t.cavalry
                ),
                14.0,
                INK,
            );
            if army.status == ArmyStatus::Moving
                && let (Some(from), Some(to)) = (army.departed_at, army.arrives_at)
            {
                spawn_progress(p, "Marching", from, to, Color::srgb(0.4, 0.65, 0.95));
            } else if army.status == ArmyStatus::Idle && army.ready_at <= s.server_now() {
                button(
                    p,
                    Action::PickArmy(army.id),
                    true,
                    "Send somewhere",
                    None,
                    Val::Percent(100.0),
                );
            } else {
                text_line(p, "Not ready yet.", 13.0, DIM);
            }
        }
        match here {
            Here::Capital => {
                let level = s.economy.as_ref().map_or(1, |e| e.settlement_level);
                text_line(p, format!("Town hall - level {level}"), 16.0, INK);
                text_line(p, "Health 100%", 14.0, DIM);
                let total = config.builders(level);
                let busy = s.economy.as_ref().map_or(0, |e| e.queue.len()).min(total);
                text_line(
                    p,
                    format!("Builders {}/{total} free", total - busy),
                    14.0,
                    INK,
                );
                text_line(
                    p,
                    "The town hall makes builders. Build a barracks, archery range or stable to train troops.",
                    13.0,
                    DIM,
                );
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
                if let Some(kind) = b.kind.trains() {
                    let military = &config.military;
                    let cost = tol_core::economy::recruit_cost(military, kind, RECRUIT_SQUAD)
                        .unwrap_or_default();
                    let sub = [
                        ("f", cost.food),
                        ("w", cost.wood),
                        ("s", cost.stone),
                        ("g", cost.gold),
                    ]
                    .iter()
                    .filter(|(_, v)| *v > 0)
                    .map(|(n, v)| format!("{v}{n}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                    button(
                        p,
                        Action::Recruit(kind),
                        !b.damaged,
                        &format!("Train {RECRUIT_SQUAD} {}", unit_name(kind)),
                        Some(sub),
                        Val::Percent(100.0),
                    );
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
                    match claim_view(s, &world, (q, r)) {
                        Ok(cost) => {
                            let gold = s.economy.as_ref().map_or(0, |e| {
                                e.resources
                                    .iter()
                                    .find(|x| x.resource == ResourceKind::Gold)
                                    .map_or(0, |x| x.amount)
                            });
                            text_line(p, "Free land next to yours.", 14.0, INK);
                            text_line(
                                p,
                                format!("Claim cost: {cost} gold  (you have {gold})"),
                                13.0,
                                DIM,
                            );
                            button(
                                p,
                                Action::Claim,
                                gold >= cost,
                                "Claim this tile",
                                Some(format!("{cost} gold")),
                                Val::Percent(100.0),
                            );
                        }
                        Err(why) => text_line(p, format!("Cannot claim: {why}."), 14.0, DIM),
                    }
                    return;
                }
                text_line(p, "Empty ground.", 14.0, DIM);
                button(
                    p,
                    Action::OpenBuild,
                    true,
                    "Build...",
                    None,
                    Val::Percent(100.0),
                );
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

/// The march an army would make to `to` (the tiles it enters and the travel seconds), by the server's own rule.
fn march_plan(
    army: &tol_protocol::military::ArmyDto,
    to: (i32, i32),
    world: &WorldMap,
) -> Result<(Vec<AxialCoord>, i64), &'static str> {
    let military = EconomyConfig::default().military;
    let from = AxialCoord::new(army.q, army.r);
    let dest = AxialCoord::new(to.0, to.1);
    if from == dest {
        return Err("it is already there");
    }
    let generated = worldgen::generate_tile(&world.config, dest).ok_or("outside the map")?;
    if tol_core::combat::movement_cost_percent(generated.terrain).is_none() {
        return Err("that ground is impassable");
    }
    let speed = UnitKind::ALL
        .iter()
        .filter(|k| army.troops.get(**k) > 0)
        .filter_map(|k| military.unit(*k).map(|u| u.speed_percent))
        .min()
        .unwrap_or(100);
    tol_core::pathfinding::find_path(
        &world.config,
        from,
        dest,
        military.max_move_distance,
        military.seconds_per_tile,
        speed,
    )
    .map(|p| (p.tiles, p.seconds))
    .ok_or("too far or no route")
}

/// The building being placed, drawn translucent on the tapped tile: green where it fits, red where it does not.
#[derive(Component)]
struct PlacementGhost;

/// What the ghost was last drawn for: the building, its tile, and whether it fits.
type GhostKey = Option<(BuildingKind, (i32, i32), bool)>;

#[allow(clippy::too_many_arguments)]
fn placement_ghost(
    mut commands: Commands,
    art: Option<Res<crate::art::Art>>,
    placing: Res<Placing>,
    selected: Res<Selected>,
    session: Res<Session>,
    world: Res<WorldMap>,
    ghosts: Query<Entity, With<PlacementGhost>>,
    mut last: Local<GhostKey>,
) {
    let Some(art) = art else {
        return;
    };
    let want = placing.0.zip(selected.0).map(|(kind, tile)| {
        let ok = placement::first_block(&evaluate(kind, tile, &session.state, &world)).is_none();
        (kind, tile, ok)
    });
    if *last == want {
        return;
    }
    *last = want;
    for e in &ghosts {
        commands.entity(e).despawn();
    }
    if let Some((kind, tile, ok)) = want {
        let tint = if ok {
            Color::srgba(0.55, 1.0, 0.55, 0.72)
        } else {
            Color::srgba(1.0, 0.45, 0.4, 0.72)
        };
        let index = BuildingKind::ALL
            .iter()
            .position(|k| *k == kind)
            .unwrap_or(0);
        if let Some(e) =
            crate::art::spawn_ghost(&mut commands, &art, index as i16, tint, tile_pos(tile))
        {
            commands.entity(e).insert(PlacementGhost);
        }
    }
}

/// Show the silhouette outline of the building whose footprint contains the selected tile.
fn outline_selected(
    selected: Res<Selected>,
    placing: Res<Placing>,
    buildings: Query<(&BuildingAt, &Children)>,
    mut outlines: Query<&mut Visibility, With<crate::art::SelectOutline>>,
) {
    for (at, children) in &buildings {
        let on = placing.0.is_none()
            && selected.0.is_some_and(|(q, r)| {
                placement::footprint(at.kind, AxialCoord::new(at.q, at.r))
                    .contains(&AxialCoord::new(q, r))
            });
        let want = if on {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        for child in children.iter() {
            if let Ok(mut v) = outlines.get_mut(child) {
                v.set_if_neq(want);
            }
        }
    }
}

fn hex_ring(centre: Vec2, radius: f32) -> [Vec2; 7] {
    std::array::from_fn(|k| {
        let a = std::f32::consts::FRAC_PI_6 + std::f32::consts::FRAC_PI_3 * (k % 6) as f32;
        centre + Vec2::new(a.cos(), a.sin() * GROUND_Y) * radius
    })
}

/// A soft glowing ellipse on the ground (squashed like the ground itself): the halo of a building being
/// placed. `scale` is in tiles of reach (1.0 = one tile).
fn draw_halo(gizmos: &mut Gizmos, centre: Vec2, scale: f32, colour: (f32, f32, f32), alpha: f32) {
    let (r, g, b) = colour;
    let base = Vec2::new(HEX_SIZE * 1.6 * scale, HEX_SIZE * 1.6 * scale * GROUND_Y);
    let iso = Isometry2d::from_translation(centre);
    for (k, a) in [
        (1.24, 0.30),
        (1.12, 0.60),
        (1.0, 1.0),
        (0.9, 0.7),
        (0.78, 0.55),
        (0.66, 0.45),
        (0.54, 0.38),
        (0.42, 0.32),
        (0.30, 0.26),
        (0.18, 0.2),
    ] {
        gizmos.ellipse_2d(
            iso,
            base * k,
            Color::srgba(r, g, b, (a * alpha).clamp(0.0, 1.0)),
        );
    }
}

/// The edges between `tiles` and everything outside them: the outline of a region of hexes, as ground segments.
fn region_outline(tiles: &std::collections::HashSet<(i32, i32)>) -> Vec<(Vec2, Vec2)> {
    let mut out = Vec::new();
    for &(q, r) in tiles {
        let c = AxialCoord::new(q, r);
        let corners = hex_ring(tile_pos((q, r)), HEX_SIZE);
        for n in hex::neighbors(c) {
            if tiles.contains(&(n.q, n.r)) {
                continue;
            }
            // The shared edge is the pair of corners nearest the midpoint towards that neighbour.
            let mid = (tile_pos((q, r)) + tile_pos((n.q, n.r))) * 0.5;
            let mut best = (f32::MAX, 0);
            for k in 0..6 {
                let d = ((corners[k] + corners[k + 1]) * 0.5).distance(mid);
                if d < best.0 {
                    best = (d, k);
                }
            }
            out.push((corners[best.1], corners[best.1 + 1]));
        }
    }
    out
}

/// Region outlines cached for the data revision they were built from.
type Outlines = (u64, Vec<(Vec2, Vec2)>, Vec<(Vec2, Vec2)>);

#[allow(clippy::too_many_arguments)]
fn draw_overlays(
    mut gizmos: Gizmos,
    time: Res<Time>,
    selected: Res<Selected>,
    placing: Res<Placing>,
    marching: Res<Marching>,
    session: Res<Session>,
    world: Res<WorldMap>,
    mut outlines: Local<Outlines>,
) {
    // Your land and other players' land in sight are drawn as outlines of the whole region (not tile by tile),
    // rebuilt only when the data changes.
    if outlines.0 != session.state.revision {
        let foreign: std::collections::HashSet<(i32, i32)> = session
            .state
            .foreign_tiles()
            .iter()
            .map(|t| (t.q, t.r))
            .collect();
        *outlines = (
            session.state.revision,
            region_outline(&session.state.territory),
            region_outline(&foreign),
        );
    }
    let t = time.elapsed_secs();
    // Placing on ground that is not yours: the outline of your land flashes red.
    let mut flash = false;
    let mut halo: Option<(Vec2, f32, bool)> = None;
    if let (Some(kind), Some((q, r))) = (placing.0, selected.0) {
        let verdict = evaluate(kind, (q, r), &session.state, &world);
        flash = verdict
            .iter()
            .any(|(_, b)| matches!(b, Some(Blocked::NotOwned)));
        let reach = if placement::radius(kind) > 0 {
            2.2
        } else {
            1.0
        };
        halo = Some((
            tile_pos((q, r)),
            reach,
            placement::first_block(&verdict).is_none(),
        ));
    }
    let own = if flash {
        Color::srgba(1.0, 0.2, 0.15, 0.35 + 0.65 * (0.5 + 0.5 * (t * 14.0).sin()))
    } else {
        Color::srgba(0.98, 0.80, 0.30, 0.30)
    };
    for &(a, b) in &outlines.1 {
        gizmos.line_2d(a, b, own);
    }
    for &(a, b) in &outlines.2 {
        gizmos.line_2d(a, b, Color::srgba(0.9, 0.25, 0.2, 0.28));
    }
    if let Some((centre, reach, ok)) = halo {
        let pulse = 0.85 + 0.15 * (t * 3.0).sin();
        let colour = if ok {
            (0.30, 0.90, 0.35)
        } else {
            (0.95, 0.25, 0.22)
        };
        draw_halo(&mut gizmos, centre, reach, colour, pulse);
        return;
    }
    let Some((q, r)) = selected.0 else {
        return;
    };
    // A march preview: the route as a blue line with a halo on the destination.
    if let Some(id) = marching.0 {
        if let Some(army) = session.state.armies.iter().find(|a| a.id == id) {
            let dest = tile_pos((q, r));
            match march_plan(army, (q, r), &world) {
                Ok((tiles, _)) => {
                    let mut points = vec![tile_pos((army.q, army.r))];
                    points.extend(tiles.iter().map(|t| tile_pos((t.q, t.r))));
                    gizmos.linestrip_2d(points, Color::srgba(0.4, 0.65, 0.98, 0.95));
                    draw_halo(&mut gizmos, dest, 0.7, (0.4, 0.65, 0.98), 1.0);
                }
                Err(_) => draw_halo(&mut gizmos, dest, 0.7, (0.95, 0.25, 0.22), 1.0),
            }
        }
        return;
    }
    // A selected building is outlined on its own silhouette instead (`outline_selected`).
    if matches!(
        what_is_at(&session.state, (q, r)),
        Here::Built(..) | Here::Constructing(_)
    ) {
        return;
    }
    draw_halo(&mut gizmos, tile_pos((q, r)), 0.7, (1.0, 1.0, 1.0), 0.8);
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
    if let Ok(v) = std::env::var("TOL_CLAIM") {
        let n: Vec<i32> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
        if n.len() == 2 {
            api.send(Command::Claim { q: n[0], r: n[1] });
        }
    }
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

/// `TOL_RECRUIT=spearman|archer|cavalry` trains a squad once signed in; `TOL_MARCH=q,r` then sends the first
/// idle army there (for checking the march without a pointer).
fn dev_army_hooks(session: Res<Session>, api: Res<Api>, mut step: Local<u8>) {
    if *step >= 2 || !session.state.signed_in || session.state.economy.is_none() {
        return;
    }
    if *step == 0 {
        *step = 1;
        if let Ok(line) = std::env::var("TOL_SAY") {
            api.send(Command::Say { body: line });
        }
        if let Ok(name) = std::env::var("TOL_RECRUIT") {
            let mut troops = Troops::default();
            match name.to_lowercase().as_str() {
                "archer" => troops.archers = RECRUIT_SQUAD,
                "cavalry" => troops.cavalry = RECRUIT_SQUAD,
                _ => troops.spearmen = RECRUIT_SQUAD,
            }
            api.send(Command::Recruit { troops });
        }
        return;
    }
    let Ok(v) = std::env::var("TOL_MARCH") else {
        *step = 2;
        return;
    };
    let n: Vec<i32> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
    if let (2, Some(army)) = (
        n.len(),
        session
            .state
            .armies
            .iter()
            .find(|a| a.status == ArmyStatus::Idle),
    ) {
        api.send(Command::March {
            id: army.id,
            q: n[0],
            r: n[1],
        });
        *step = 2;
    }
}

const CHAT_LINES: [&str; 4] = ["Hello!", "Peace?", "Good luck", "Need allies"];

/// The left-hand world panel: territory ranking, recent chat with canned lines (text entry is not built yet),
/// and alliance offers waiting for an answer.
fn rebuild_world_panel(
    mut commands: Commands,
    open: Res<WorldPanel>,
    session: Res<Session>,
    panel: Query<Entity, With<WorldRoot>>,
    mut last: Local<(bool, u64)>,
) {
    let key = (open.0, session.state.revision);
    if *last == key {
        return;
    }
    *last = key;
    for e in &panel {
        commands.entity(e).despawn();
    }
    if !open.0 {
        return;
    }
    let social = &session.state.social;
    commands
        .spawn((
            WorldRoot,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(BAR_H),
                left: Val::Px(0.0),
                bottom: Val::Px(0.0),
                width: Val::Px(PANEL_W),
                padding: UiRect::all(Val::Px(10.0)),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(6.0),
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(PANEL_BG),
        ))
        .with_children(|p| {
            text_line(p, "Territory ranking", 16.0, INK);
            match &social.board {
                Some(board) => {
                    for e in &board.entries {
                        text_line(
                            p,
                            format!("{}. {}  -  {}", e.rank, e.name, e.score),
                            13.0,
                            DIM,
                        );
                    }
                    if let Some(me) = &board.me {
                        text_line(p, format!("You: #{}  -  {}", me.rank, me.score), 13.0, INK);
                    }
                }
                None => text_line(p, "(not loaded)", 13.0, DIM),
            }
            if !social.offers.is_empty() {
                text_line(p, "Alliance offers", 16.0, INK);
                for offer in &social.offers {
                    if offer.status != "pending" {
                        continue;
                    }
                    button(
                        p,
                        Action::AcceptOffer(offer.id),
                        true,
                        &format!("Accept {}h pact", offer.term_hours),
                        Some(format!(
                            "from {}",
                            &offer.proposer_player_id.to_string()[..8]
                        )),
                        Val::Percent(100.0),
                    );
                }
            }
            text_line(p, "World chat", 16.0, INK);
            for m in social.chat.iter().rev().take(6).rev() {
                let who = social
                    .board
                    .as_ref()
                    .and_then(|b| b.entries.iter().find(|e| e.player_id == m.sender_player_id))
                    .map_or_else(
                        || m.sender_player_id.to_string()[..6].to_string(),
                        |e| e.name.clone(),
                    );
                text_line(p, format!("{who}: {}", m.body), 13.0, DIM);
            }
            p.spawn(Node {
                flex_wrap: FlexWrap::Wrap,
                column_gap: Val::Px(8.0),
                row_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|row| {
                for line in CHAT_LINES {
                    button(row, Action::Say(line), true, line, None, Val::Percent(48.0));
                }
            });
        });
}

/// Props that were harvested stay hidden until the server says they have grown back.
fn hide_depleted(session: Res<Session>, mut props: Query<(&crate::art::Prop, &mut Visibility)>) {
    let now = session.state.server_now();
    let gone = |tile: (i32, i32), index: u8| {
        session
            .state
            .depleted
            .iter()
            .any(|d| (d.q, d.r, d.prop) == (tile.0, tile.1, index) && d.respawn_at > now)
    };
    for (prop, mut visibility) in &mut props {
        let want = if gone(prop.tile, prop.index) {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        visibility.set_if_neq(want);
    }
}

/// `TOL_PROP=q,r,index` picks that prop once signed in, and `TOL_HARVEST=1` then gathers it (for checking the
/// harvest without a pointer).
fn dev_prop_hook(
    session: Res<Session>,
    api: Res<Api>,
    world: Res<WorldMap>,
    mut sel_prop: ResMut<SelectedProp>,
    mut selected: ResMut<Selected>,
    mut step: Local<u8>,
) {
    if *step >= 2 || !session.state.signed_in || session.state.economy.is_none() {
        return;
    }
    let Ok(v) = std::env::var("TOL_PROP") else {
        *step = 2;
        return;
    };
    let mut n: Vec<i32> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
    if v == "auto" {
        // the first harvestable prop on my land
        let mut tiles: Vec<&(i32, i32)> = session.state.territory.iter().collect();
        tiles.sort();
        if let Some((t, p)) = tiles.into_iter().find_map(|t| {
            tol_core::props::tile_props(&world.config, AxialCoord::new(t.0, t.1))
                .into_iter()
                .find(|p| tol_core::props::yield_of(p.def.class).is_some())
                .map(|p| (*t, p))
        }) {
            n = vec![t.0, t.1, i32::from(p.index)];
        }
    }
    if n.len() != 3 {
        *step = 2;
        return;
    }
    let coord = AxialCoord::new(n[0], n[1]);
    let Some(prop) = tol_core::props::tile_props(&world.config, coord)
        .into_iter()
        .find(|p| i32::from(p.index) == n[2])
    else {
        *step = 2;
        return;
    };
    if *step == 0 {
        sel_prop.0 = Some((n[0], n[1], prop.index, prop.def));
        selected.0 = Some((n[0], n[1]));
        *step = 1;
        return;
    }
    *step = 2;
    if std::env::var_os("TOL_HARVEST").is_some() {
        api.send(Command::Harvest {
            q: n[0],
            r: n[1],
            prop: prop.index,
        });
    }
}
