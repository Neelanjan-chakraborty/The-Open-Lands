use std::collections::{HashMap, HashSet};

mod api;
mod armies;
mod art;
mod bake;
mod battle;
mod camera;
mod cards;
mod dm;
mod fog;
mod google;
mod hud;
mod live;
mod menu;
mod minimap;
mod namescreen;
mod native_input;
mod netlive;
mod roads;
mod screens;
mod settings;
mod share;
mod shop;
mod sidebar;
mod tags;
mod textinput;
mod theme;
mod theme_art;
mod townhall;
mod tutorial;
mod ui;
mod workers;
mod world;

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};
use tol_config::WorldConfig;
use tol_model::AxialCoord;

use art::HEX_SIZE;
use world::{WorldMap, tile_pos};

/// The desktop window: 1280x720, or `TOL_WINDOW=800x360` to check the layout at a phone's size.
fn window_size() -> (u32, u32) {
    std::env::var("TOL_WINDOW")
        .ok()
        .and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((1280, 720))
}

#[bevy_main]
pub fn main() {
    App::new()
        .insert_resource(ClearColor(bake::MIST))
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "The Open Lands".to_string(),
                resolution: window_size().into(),
                resizable: true,
                ..default()
            }),
            ..default()
        }))
        .add_plugins((
            live::LivePlugin,
            camera::CameraPlugin,
            api::ApiPlugin,
            ui::UiPlugin,
            hud::HudPlugin,
            sidebar::SidebarPlugin,
            minimap::MiniMapPlugin,
            settings::SettingsPlugin,
            screens::ScreensPlugin,
            workers::WorkersPlugin,
            armies::ArmiesPlugin,
            roads::RoadsPlugin,
        ))
        .add_plugins((
            menu::MenuPlugin,
            textinput::TextInputPlugin,
            namescreen::NameScreenPlugin,
            tutorial::TutorialPlugin,
            share::SharePlugin,
            google::GooglePlugin,
            fog::FogPlugin,
            townhall::TownPlugin,
            tags::TagsPlugin,
            battle::BattlePlugin,
        ))
        .add_systems(PreStartup, theme::load)
        .add_systems(Update, (theme::restyle, theme::animate_shine))
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                bake::prepare_source,
                bake::start_jobs,
                bake::finish_jobs,
                bake::drift_clouds,
            )
                .chain(),
        )
        .add_systems(
            Update,
            (
                world::stream_chunks,
                art::fade_in,
                art::animate,
                live::hud,
                tint_owned_tiles,
                centre_on_home,
                showcase,
                sync_live_world,
                screenshot_when_asked,
                pan_test,
            ),
        )
        .run();
}

/// `TOL_START=q,r` overrides the dev start tile.
fn start_tile(config: &WorldConfig) -> AxialCoord {
    let wanted = std::env::var("TOL_START")
        .ok()
        .and_then(|s| {
            let v: Vec<i32> = s.split(',').filter_map(|p| p.trim().parse().ok()).collect();
            (v.len() == 2).then(|| AxialCoord::new(v[0], v[1]))
        })
        .unwrap_or(world::DEFAULT_START);
    world::nearest_land(config, wanted)
}

pub(crate) fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    assets: Res<AssetServer>,
    mut images: ResMut<Assets<Image>>,
) {
    // The client must use the same world as the server; today that is the default world (seed 42).
    let config = WorldConfig {
        seed: 42,
        width: 256,
        height: 256,
        chunk_size: 16,
    };
    let start = start_tile(&config);
    let at = tile_pos((start.q, start.r));
    // No MSAA: sprite art does not need it and 4x multisampling is costly on a phone GPU.
    commands.spawn((Camera2d, Msaa::Off, Transform::from_xyz(at.x, at.y, 100.0)));
    commands.insert_resource(Start(start));
    commands.insert_resource(camera::Bounds(WorldMap::new(config.clone()).bounds()));
    commands.insert_resource(WorldMap::new(config));
    commands.insert_resource(art::Art::load(&assets, &mut images));
    commands.insert_resource(bake::PendingChunks::default());
    commands.insert_resource(bake::Bake::default());
    commands.insert_resource(world::Blockers::default());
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
    spawn_title(&mut commands);
}

/// The tile the camera starts on.
#[derive(Resource)]
struct Start(AxialCoord);

#[derive(Resource)]
struct Overlays {
    mesh: Handle<Mesh>,
    mine: Handle<ColorMaterial>,
    other: Handle<ColorMaterial>,
    spawned: HashMap<(i32, i32), (Entity, bool)>,
}

/// Move the camera to the player's settlement once the mirror says where it is.
fn centre_on_home(
    state: Res<live::LiveState>,
    session: Res<api::Session>,
    mut done: Local<bool>,
    mut camera: Query<&mut Transform, With<Camera2d>>,
) {
    if *done {
        return;
    }
    let home = state.current.home.or(session.state.home);
    if let (Some(home), Ok(mut transform)) = (home, camera.single_mut()) {
        let at = tile_pos(home);
        transform.translation.x = at.x;
        transform.translation.y = at.y;
        *done = true;
    }
}

/// Mark tiles somebody holds (gold: where I have a building, red: others),
/// following the live mirror as it changes.
fn tint_owned_tiles(
    state: Res<live::LiveState>,
    overlays: Option<ResMut<Overlays>>,
    mut commands: Commands,
) {
    let Some(mut overlays) = overlays else {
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
        let at = tile_pos(key);
        let material = if mine {
            overlays.mine.clone()
        } else {
            overlays.other.clone()
        };
        let entity = commands
            .spawn((
                Mesh2d(overlays.mesh.clone()),
                MeshMaterial2d(material),
                Transform::from_xyz(at.x, at.y, 1.0),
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

/// The title card, shown only while connecting.
#[derive(Component)]
pub(crate) struct TitleUi;

fn spawn_title(commands: &mut Commands) {
    commands.spawn((
        TitleUi,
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
        TitleUi,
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
        TitleUi,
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
        TitleUi,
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

/// The demo scene (every building, every state, walking units) is opt-in now that there is a real game.
fn showcase_enabled() -> bool {
    std::env::var_os("TOL_SHOWCASE").is_some() || option_env!("TOL_SHOWCASE").is_some()
}

/// With no live mirror configured, show the art once the tiles around the start are in: every unit
/// walking, a few attacking, and the buildings (one per hex, a free hex between them).
#[allow(clippy::too_many_arguments)]
fn showcase(
    mut commands: Commands,
    art: Option<Res<art::Art>>,
    start: Option<Res<Start>>,
    world: Res<WorldMap>,
    bake: Res<bake::Bake>,
    mut blockers: ResMut<world::Blockers>,
    props: Query<(Entity, &art::Prop)>,
    mut done: Local<bool>,
) {
    let (Some(art), Some(start)) = (art, start) else {
        return;
    };
    if *done
        || !showcase_enabled()
        || option_env!("TOL_LIVE_MAC").is_some()
        || world.spawned.len() < 6
        || bake.busy()
    {
        return;
    }
    *done = true;
    let tile = |dq: i32, dr: i32| tile_pos((start.0.q + dq, start.0.r + dr));
    let mut zones = Vec::new();
    // every kind, built, each in its own player colour; a second row shows one building through all its states
    let kinds = i16::try_from(art.building_kind_count()).unwrap_or(0);
    for kind in 0..kinds {
        let at = tile(2 * (i32::from(kind) - i32::from(kinds) / 2), 0);
        art::spawn_building(
            &mut commands,
            &art,
            kind,
            "built",
            art::team_colour(kind as usize),
            at,
        );
        zones.push((at, art::building_radius(&art, kind)));
    }
    let shown = std::env::var("TOL_SHOW_KIND")
        .ok()
        .and_then(|v| v.parse::<i16>().ok())
        .unwrap_or(4);
    for (i, state) in ["foundation", "building", "built", "fire", "broken", "burnt"]
        .iter()
        .enumerate()
    {
        let at = tile(2 * (i as i32 - 3) + 1, 6);
        art::spawn_building(
            &mut commands,
            &art,
            shown,
            state,
            art::team_colour(i + 1),
            at,
        );
        zones.push((at, art::building_radius(&art, shown)));
    }
    let walkers = [
        "spearman",
        "archer",
        "cavalry",
        "worker",
        "scout",
        "commander",
        "merchant",
        "settlers",
        "refugees",
    ];
    for (i, unit) in walkers.iter().enumerate() {
        let at = tile(i as i32 - 4, 3);
        zones.push((at, art::UNIT_RADIUS));
        let facing = if i % 2 == 0 { "front" } else { "back" };
        art::spawn_unit(&mut commands, &art, unit, "walk", facing, at);
    }
    for (i, unit) in ["spearman", "archer", "commander", "cavalry", "scout"]
        .iter()
        .enumerate()
    {
        let at = tile(i as i32 - 2, -3);
        zones.push((at, art::UNIT_RADIUS));
        let facing = if i % 2 == 0 { "front" } else { "back" };
        art::spawn_unit(&mut commands, &art, unit, "attack", facing, at);
    }
    for (at, r) in &zones {
        world::clear_props(&mut commands, &props, *at, *r);
    }
    blockers.showcase = zones;
}

/// `TOL_SCREENSHOT=/path/to.png` saves the first stable frame and quits (for checking the art on desktop).
fn screenshot_when_asked(
    camera: Query<&Transform, With<Camera2d>>,
    start: Res<Start>,
    mut commands: Commands,
    mut frames: Local<u32>,
    mut exit: MessageWriter<AppExit>,
) {
    let Ok(path) = std::env::var("TOL_SCREENSHOT") else {
        return;
    };
    *frames += 1;
    let at: u32 = std::env::var("TOL_SCREENSHOT_FRAME")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(420);
    if *frames == at {
        if let Ok(t) = camera.single() {
            eprintln!(
                "camera {:?} start {:?}",
                t.translation.truncate(),
                tile_pos((start.0.q, start.0.r))
            );
        }
        commands
            .spawn(bevy::render::view::screenshot::Screenshot::primary_window())
            .observe(bevy::render::view::screenshot::save_to_disk(path));
    }
    if *frames == at + 60 {
        exit.write(AppExit::Success);
    }
}

/// Marks sprites that exist because the mirror says so (rebuilt when the mirror's world changes).
#[derive(Component)]
struct LiveEntity;

/// Draw the live world: the player's and allies' buildings and armies, from the mirror. Rebuilt only
/// when the snapshot's contents change.
/// The player's own buildings as the server's economy snapshot reports them: built ones, and builds under way
/// (a foundation for the first 40%, then the rising frame), for when there is no live mirror.
/// My armies from the API (when there is no live mirror).
/// `LiveBuilding.kind` of the town hall.
const TOWNHALL_KIND: i16 = -1;

fn session_armies(session: &api::Session) -> Vec<live::LiveArmy> {
    let mut out: Vec<live::LiveArmy> = session
        .state
        .armies
        .iter()
        .map(|a| live::LiveArmy {
            id: a.id.to_string(),
            q: a.q,
            r: a.r,
            dest: a
                .destination
                .as_ref()
                .filter(|_| a.status == tol_model::ArmyStatus::Moving)
                .map(|d| (d.q, d.r)),
            unit: if a.troops.cavalry >= a.troops.spearmen && a.troops.cavalry >= a.troops.archers {
                "cavalry"
            } else if a.troops.archers > a.troops.spearmen {
                "archer"
            } else {
                "spearman"
            },
            mine: true,
        })
        .collect();
    out.extend(
        session
            .state
            .foreign_armies()
            .into_iter()
            .map(|a| live::LiveArmy {
                id: a.id.to_string(),
                q: a.q,
                r: a.r,
                dest: None,
                unit: if a.troops.cavalry >= a.troops.spearmen
                    && a.troops.cavalry >= a.troops.archers
                {
                    "cavalry"
                } else if a.troops.archers > a.troops.spearmen {
                    "archer"
                } else {
                    "spearman"
                },
                mine: false,
            }),
    );
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

fn session_buildings(session: &api::Session) -> Vec<live::LiveBuilding> {
    let Some(e) = &session.state.economy else {
        return Vec::new();
    };
    let kind_index = |k: tol_model::BuildingKind| {
        tol_model::BuildingKind::ALL
            .iter()
            .position(|x| *x == k)
            .unwrap_or(0) as i16
    };
    let now_us = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_micros() as i64);
    let mut out: Vec<live::LiveBuilding> = e
        .buildings
        .iter()
        .map(|b| live::LiveBuilding {
            id: b.id.to_string(),
            q: b.q,
            r: b.r,
            kind: kind_index(b.kind),
            level: b.level,
            mine: true,
            state: if b.damaged { "broken" } else { "built" },
        })
        .collect();
    for item in &e.queue {
        if let (tol_model::QueueKind::Build, Some(kind), Some(q), Some(r)) =
            (item.kind, item.building_kind, item.q, item.r)
        {
            let (from, to) = (
                item.started_at.timestamp_micros(),
                item.completes_at.timestamp_micros(),
            );
            let progress = (now_us - from) as f64 / (to - from).max(1) as f64;
            out.push(live::LiveBuilding {
                id: item.id.to_string(),
                q,
                r,
                kind: kind_index(kind),
                level: 1,
                mine: true,
                state: if progress < 0.4 {
                    "foundation"
                } else {
                    "building"
                },
            });
        }
    }
    // Buildings that allies share with me.
    if let Some(v) = &session.state.vision {
        let now_ms = session.state.server_now().timestamp_millis();
        out.extend(v.buildings.iter().map(|b| live::LiveBuilding {
            id: format!("shared-{},{}", b.q, b.r),
            q: b.q,
            r: b.r,
            kind: b.kind,
            level: b.level,
            mine: false,
            // somebody else's site: the foundation, then the rising frame, as for my own builds
            state: match b.site {
                Some((from, to)) if ((now_ms - from) as f64 / (to - from).max(1) as f64) < 0.4 => {
                    "foundation"
                }
                Some(_) => "building",
                None => "built",
            },
        }));
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

#[allow(clippy::too_many_arguments)]
fn sync_live_world(
    mut commands: Commands,
    state: Res<live::LiveState>,
    session: Res<api::Session>,
    art: Option<Res<art::Art>>,
    mut blockers: ResMut<world::Blockers>,
    props: Query<(Entity, &art::Prop)>,
    old: Query<Entity, With<LiveEntity>>,
    mut last: Local<(Vec<live::LiveBuilding>, Vec<live::LiveArmy>)>,
) {
    let Some(art) = art else {
        return;
    };
    // The mirror when it is connected; otherwise what the server's economy says.
    let live_now = &state.current;
    let (mut buildings, armies) = if live_now.connected {
        (live_now.buildings.clone(), live_now.armies.clone())
    } else {
        (session_buildings(&session), session_armies(&session))
    };
    // The town hall stands on the capital (kind -1 marks it: it is not a building you can place).
    if let Some((q, r)) = live_now.home.or(session.state.home) {
        buildings.push(live::LiveBuilding {
            id: "townhall".into(),
            q,
            r,
            kind: TOWNHALL_KIND,
            level: 1,
            mine: true,
            state: "built",
        });
    }
    // Other players' town halls that I can see.
    if let Some(v) = &session.state.vision {
        buildings.extend(v.settlements.iter().map(|s| live::LiveBuilding {
            id: format!("townhall-{},{}", s.q, s.r),
            q: s.q,
            r: s.r,
            kind: TOWNHALL_KIND,
            level: s.level,
            mine: false,
            state: "built",
        }));
    }
    if last.0 == buildings && last.1 == armies {
        return;
    }
    *last = (buildings.clone(), armies.clone());
    for entity in &old {
        commands.entity(entity).despawn();
    }
    blockers.live.clear();
    for building in &buildings {
        let at = tile_pos((building.q, building.r));
        if building.kind == TOWNHALL_KIND {
            blockers.live.push((at, art::TOWNHALL_RADIUS));
            world::clear_props(&mut commands, &props, at, art::TOWNHALL_RADIUS);
            let team = art::team_colour(if building.mine { 1 } else { 0 });
            if let Some(entity) = art::spawn_townhall(&mut commands, &art, team, at) {
                // it selects like any one-tile building (the outline follows the selected tile)
                commands.entity(entity).insert((
                    LiveEntity,
                    ui::BuildingAt {
                        kind: tol_model::BuildingKind::House,
                        q: building.q,
                        r: building.r,
                    },
                ));
            }
            continue;
        }
        let radius = art::building_radius(&art, building.kind);
        blockers.live.push((at, radius));
        world::clear_props(&mut commands, &props, at, radius);
        let team = art::team_colour(if building.mine { 1 } else { 0 });
        if let Some(entity) =
            art::spawn_building(&mut commands, &art, building.kind, building.state, team, at)
        {
            commands.entity(entity).insert(LiveEntity);
            if let Some(kind) = tol_model::BuildingKind::from_code(building.kind) {
                commands.entity(entity).insert(ui::BuildingAt {
                    kind,
                    q: building.q,
                    r: building.r,
                });
            }
        }
    }
    for army in &armies {
        let pos = tile_pos((army.q, army.r));
        blockers.live.push((pos, art::UNIT_RADIUS));
        world::clear_props(&mut commands, &props, pos, art::UNIT_RADIUS);
        // Face the way it is going: down the screen = front view, up = back view; left = mirrored.
        let facing = match army.dest {
            Some(dest) => {
                let to = tile_pos(dest);
                let side = if to.x < pos.x { "_left" } else { "" };
                format!("{}{side}", if to.y <= pos.y { "front" } else { "back" })
            }
            None => "front".to_string(),
        };
        // other players' troops are tinted red, like their land
        let tint = if army.mine {
            Color::WHITE
        } else {
            Color::srgb(1.0, 0.52, 0.5)
        };
        if let Some(entity) =
            art::spawn_unit_tinted(&mut commands, &art, army.unit, "walk", &facing, pos, tint)
        {
            let mut e = commands.entity(entity);
            e.insert((LiveEntity, armies::ArmyTag(army.id.clone())));
            if army.dest.is_none() {
                e.insert(art::Paused); // standing still: hold the first frame
            }
        }
    }
}

/// `TOL_PAN_TEST=1`: scroll the camera far away and back (to check that tiles are reused, not baked again).
fn pan_test(mut frames: Local<u32>, mut camera: Query<&mut Transform, With<Camera2d>>) {
    if std::env::var_os("TOL_PAN_TEST").is_none() {
        return;
    }
    *frames += 1;
    let shift = match *frames {
        240 => 1500.0,
        480 => -1500.0,
        _ => return,
    };
    if let Ok(mut t) = camera.single_mut() {
        t.translation.x += shift;
    }
}
