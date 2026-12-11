//! The always-on heads-up display: resource chips with icons and KPIs along the top, the queue strip under
//! them and an action dock at the bottom. Everything here is small and edge-docked so the map stays in view;
//! only the rectangles of these nodes block taps (see `ui::pointer`).

use std::collections::HashMap;

use bevy::prelude::*;
use serde::Deserialize;
use tol_config::EconomyConfig;
use tol_model::{QueueKind, ResourceKind};

use crate::{
    api::Session,
    ui::{Action, BAR_H, DIM, INK, PANEL_BG, Tappable, kind_name, resource_name, spawn_progress},
};

/// Height of one queue card row under the top bar.
const QUEUE_TOP: f32 = BAR_H + 6.0;
const ICON_PX: f32 = 24.0;
/// The window height the layout is designed for: a shorter window (a phone held sideways) shrinks the whole
/// interface to fit, never below `MIN_UI_SCALE`.
const DESIGN_H: f32 = 460.0;
const MIN_UI_SCALE: f32 = 0.62;

/// True on a short window (a phone): the HUD drops its secondary lines and the sheets use smaller cards.
#[derive(Resource, Default)]
pub struct Compact(pub bool);

/// Marks a HUD node whose rectangle belongs to the interface: a press inside it never moves the map.
#[derive(Component)]
pub struct HudRect;

/// A panel whose content scrolls: drag a finger (or turn the wheel) over it.
#[derive(Component)]
pub struct Scrollable;

#[derive(Component)]
struct TopBar;
#[derive(Component)]
struct ChipsRoot;
#[derive(Component)]
struct QueueRoot;
#[derive(Component)]
struct StatusText;
/// The chip behind a toast.
#[derive(Component)]
struct StatusChip;

#[derive(Deserialize)]
struct SheetMeta {
    sprites: HashMap<String, SpriteMeta>,
}

#[derive(Deserialize)]
struct SpriteMeta {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// The icon sheets (economy, military, ui), each a handle plus the rectangle of every icon.
#[derive(Resource, Default)]
pub struct Icons {
    sheets: HashMap<&'static str, (Handle<Image>, HashMap<String, Rect>)>,
}

impl Icons {
    /// An icon node, `ICON_PX` tall, or an empty spacer when the icon is unknown.
    pub fn node(&self, sheet: &str, name: &str) -> impl Bundle {
        self.node_sized(sheet, name, ICON_PX)
    }

    /// An icon as a world sprite (for a load carried over a worker's head), `px` tall.
    pub fn sprite(&self, sheet: &str, name: &str, px: f32) -> Option<Sprite> {
        let (image, rects) = self.sheets.get(sheet)?;
        let rect = *rects.get(name)?;
        let mut sprite = Sprite::from_image(image.clone());
        sprite.rect = Some(rect);
        sprite.custom_size = Some(Vec2::new(px * rect.width() / rect.height(), px));
        Some(sprite)
    }

    /// Like `node`, `px` tall.
    pub fn node_sized(&self, sheet: &str, name: &str, px: f32) -> impl Bundle {
        let found = self
            .sheets
            .get(sheet)
            .and_then(|(image, rects)| Some((image.clone(), *rects.get(name)?)));
        let (image, rect) = found.unzip();
        let aspect = rect.map_or(1.0, |r| r.width() / r.height());
        let mut node = image.map_or_else(ImageNode::default, ImageNode::new);
        node.rect = rect;
        (
            node,
            Node {
                height: Val::Px(px),
                aspect_ratio: Some(aspect),
                ..default()
            },
        )
    }
}

pub struct HudPlugin;

impl Plugin for HudPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Icons>()
            .init_resource::<Compact>()
            .add_systems(Startup, (load_icons, spawn_hud).chain())
            .add_systems(
                Update,
                (fit_ui, update_chips, update_queue, update_status).chain(),
            )
            .add_systems(Update, scroll_panels);
    }
}

/// Scale the interface to the window (a short window is a phone) and flag compact layouts.
fn fit_ui(
    window: Query<&Window, With<bevy::window::PrimaryWindow>>,
    mut scale: ResMut<UiScale>,
    mut compact: ResMut<Compact>,
    settings: Res<crate::settings::Settings>,
) {
    let Ok(window) = window.single() else {
        return;
    };
    let want = ((window.height() / DESIGN_H).clamp(MIN_UI_SCALE, 1.0) * settings.ui_size.factor())
        .clamp(0.5, 1.4);
    if (scale.0 - want).abs() > 0.01 {
        scale.0 = want;
    }
    let is_compact = window.height() < 520.0;
    if compact.0 != is_compact {
        compact.0 = is_compact;
    }
}

pub(crate) fn load_icons(mut icons: ResMut<Icons>, assets: Res<AssetServer>) {
    for (sheet, json) in [
        (
            "economy",
            include_str!("../assets/props/icons_economy.json"),
        ),
        (
            "military",
            include_str!("../assets/props/icons_military.json"),
        ),
        ("ui", include_str!("../assets/props/icons_ui.json")),
    ] {
        let meta: SheetMeta = serde_json::from_str(json).expect("icon sheet json");
        let rects = meta
            .sprites
            .into_iter()
            .map(|(name, s)| (name, Rect::new(s.x, s.y, s.x + s.w, s.y + s.h)))
            .collect();
        icons.sheets.insert(
            sheet,
            (
                assets.load::<Image>(format!("props/icons_{sheet}.webp")),
                rects,
            ),
        );
    }
}

fn spawn_hud(mut commands: Commands, icons: Res<Icons>) {
    // The top bar: chips on the left, the status line on the right.
    commands
        .spawn((
            TopBar,
            HudRect,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(0.0),
                width: Val::Percent(100.0),
                height: Val::Px(BAR_H),
                padding: UiRect::axes(Val::Px(16.0), Val::Px(4.0)),
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(PANEL_BG),
        ))
        .with_children(|bar| {
            bar.spawn((
                ChipsRoot,
                Node {
                    column_gap: Val::Px(14.0),
                    align_items: AlignItems::Center,
                    ..default()
                },
            ));
            bar.spawn((
                StatusChip,
                BackgroundColor(Color::NONE),
                Node {
                    max_width: Val::Percent(34.0),
                    padding: UiRect::axes(Val::Px(8.0), Val::Px(3.0)),
                    ..default()
                },
            ))
            .with_child((
                StatusText,
                Text::new(""),
                TextFont::from_font_size(12.0),
                TextColor(DIM),
            ));
        });

    // The queue strip: one small card per construction under way.
    commands.spawn((
        QueueRoot,
        HudRect,
        Node {
            position_type: PositionType::Absolute,
            top: Val::Px(QUEUE_TOP),
            right: Val::Px(10.0),
            column_gap: Val::Px(8.0),
            ..default()
        },
    ));

    // The action dock, bottom centre.
    commands
        .spawn((
            HudRect,
            Node {
                position_type: PositionType::Absolute,
                bottom: Val::Px(8.0),
                width: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                // the row passes taps through except on the buttons' own rectangles
                ..default()
            },
        ))
        .with_children(|row| {
            row.spawn((
                Node {
                    column_gap: Val::Px(8.0),
                    padding: UiRect::all(Val::Px(6.0)),
                    ..default()
                },
                BackgroundColor(PANEL_BG),
            ))
            .with_children(|dock| {
                for (action, label, sheet, icon) in [
                    (Action::OpenBuild, "Build", "economy", "build"),
                    (Action::Collect, "Collect", "economy", "storage"),
                ] {
                    dock.spawn((
                        crate::tutorial::Target::of(action),
                        Tappable {
                            action,
                            enabled: true,
                        },
                        Node {
                            flex_direction: FlexDirection::Column,
                            align_items: AlignItems::Center,
                            padding: UiRect::axes(Val::Px(14.0), Val::Px(4.0)),
                            row_gap: Val::Px(1.0),
                            ..default()
                        },
                        crate::theme::button(true),
                    ))
                    .with_children(|b| {
                        b.spawn(icons.node(sheet, icon));
                        b.spawn((
                            Text::new(label),
                            TextFont::from_font_size(13.0),
                            TextColor(INK),
                        ));
                    });
                }
            });
        });
}

/// One chip: icon, amount, and an optional second line (rate or capacity) with a fill bar.
fn chip(
    bar: &mut ChildSpawnerCommands,
    icons: &Icons,
    (sheet, icon): (&str, &str),
    amount: String,
    detail: String,
    fill: Option<f32>,
    action: Option<Action>,
) {
    let mut chip = bar.spawn(Node {
        column_gap: Val::Px(5.0),
        align_items: AlignItems::Center,
        ..default()
    });
    if let Some(action) = action {
        chip.insert((
            crate::tutorial::Target::of(action),
            Tappable {
                action,
                enabled: true,
            },
        ));
    }
    chip.with_children(|c| {
        c.spawn(icons.node(sheet, icon));
        c.spawn(Node {
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(1.0),
            min_width: Val::Px(44.0),
            ..default()
        })
        .with_children(|t| {
            t.spawn((
                Text::new(amount),
                TextFont::from_font_size(14.0),
                TextColor(INK),
            ));
            if let Some(fill) = fill {
                t.spawn((
                    Node {
                        width: Val::Percent(100.0),
                        height: Val::Px(4.0),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
                ))
                .with_child((
                    Node {
                        width: Val::Percent(fill.clamp(0.0, 1.0) * 100.0),
                        height: Val::Percent(100.0),
                        ..default()
                    },
                    BackgroundColor(if fill > 0.9 {
                        Color::srgb(0.85, 0.5, 0.2)
                    } else {
                        Color::srgb(0.6, 0.75, 0.35)
                    }),
                ));
            }
            if !detail.is_empty() {
                t.spawn((
                    Text::new(detail),
                    TextFont::from_font_size(10.0),
                    TextColor(DIM),
                ));
            }
        });
    });
}

fn update_chips(
    mut commands: Commands,
    session: Res<Session>,
    icons: Res<Icons>,
    compact: Res<Compact>,
    crew: Res<crate::workers::Crew>,
    root: Query<(Entity, Option<&Children>), With<ChipsRoot>>,
    mut last: Local<(u64, bool, u64)>,
) {
    let Ok((root, children)) = root.single() else {
        return;
    };
    let key = (session.state.revision + 1, compact.0, crew.rev);
    if *last == key {
        return;
    }
    *last = key;
    for child in children.into_iter().flat_map(|c| c.iter()) {
        commands.entity(child).despawn();
    }
    let Some(e) = &session.state.economy else {
        return;
    };
    let config = EconomyConfig::default();
    commands.entity(root).with_children(|bar| {
        for stock in &e.resources {
            let icon = match stock.resource {
                ResourceKind::Food => "food",
                ResourceKind::Wood => "wood",
                ResourceKind::Stone => "stone",
                ResourceKind::Gold => "gold",
            };
            let rate = if stock.production_per_hour == 0 {
                resource_name(stock.resource).to_owned()
            } else {
                format!("{:+}/h", stock.production_per_hour)
            };
            let fill = (stock.capacity > 0).then(|| stock.amount as f32 / stock.capacity as f32);
            chip(
                bar,
                &icons,
                ("economy", icon),
                stock.amount.to_string(),
                rate,
                fill,
                None,
            );
        }
        let pop = &e.population;
        chip(
            bar,
            &icons,
            ("economy", "population"),
            format!("{}/{}", pop.current, pop.capacity),
            if compact.0 {
                String::new()
            } else {
                format!("{} at work", pop.used)
            },
            (pop.capacity > 0).then(|| pop.current as f32 / pop.capacity as f32),
            None,
        );
        let (free, total) = if crew.members.is_empty() {
            let total = config.builders(e.settlement_level);
            (total, total)
        } else {
            crew.free_count()
        };
        chip(
            bar,
            &icons,
            ("economy", "build"),
            format!("{free}/{total}"),
            if compact.0 {
                "builders".to_owned()
            } else {
                "builders free".to_owned()
            },
            None,
            Some(Action::FreeWorker),
        );
        chip(
            bar,
            &icons,
            ("ui", "home"),
            format!("Lv {}", e.settlement_level),
            if compact.0 {
                String::new()
            } else {
                format!("mood {}", e.happiness)
            },
            None,
            None,
        );
    });
}

fn update_queue(
    mut commands: Commands,
    session: Res<Session>,
    root: Query<(Entity, Option<&Children>), With<QueueRoot>>,
    mut last: Local<u64>,
) {
    let Ok((root, children)) = root.single() else {
        return;
    };
    let revision = session.state.revision + 1;
    if *last == revision {
        return;
    }
    *last = revision;
    for child in children.into_iter().flat_map(|c| c.iter()) {
        commands.entity(child).despawn();
    }
    let Some(e) = &session.state.economy else {
        return;
    };
    let training = session
        .state
        .training
        .as_ref()
        .map_or(&[][..], |t| t.queue.as_slice());
    commands.entity(root).with_children(|strip| {
        // Training batches: one central queue, each card can be cancelled (refunded).
        for batch in training {
            strip
                .spawn((
                    Node {
                        width: Val::Px(200.0),
                        flex_direction: FlexDirection::Column,
                        padding: UiRect::all(Val::Px(6.0)),
                        row_gap: Val::Px(3.0),
                        ..default()
                    },
                    BackgroundColor(PANEL_BG),
                ))
                .with_children(|card| {
                    card.spawn((
                        Text::new(format!(
                            "Training {} {} ({})",
                            batch.troops,
                            crate::ui::unit_name(batch.kind),
                            kind_name(batch.building_kind)
                        )),
                        TextFont::from_font_size(13.0),
                        TextColor(INK),
                    ));
                    spawn_progress(
                        card,
                        "",
                        batch.starts_at,
                        batch.completes_at,
                        Color::srgb(0.85, 0.35, 0.3),
                    );
                    crate::ui::button(
                        card,
                        Action::CancelTraining(batch.id),
                        true,
                        "Cancel",
                        None,
                        Val::Percent(100.0),
                    );
                });
        }
        for item in &e.queue {
            let name = item.building_kind.map_or("Town Hall", kind_name);
            let verb = match item.kind {
                QueueKind::Build => format!("Building {name}"),
                QueueKind::UpgradeBuilding => format!("Upgrading {name}"),
                QueueKind::UpgradeSettlement => "Upgrading Town Hall".to_owned(),
                QueueKind::Repair => format!("Repairing {name}"),
            };
            strip
                .spawn((
                    Node {
                        width: Val::Px(200.0),
                        flex_direction: FlexDirection::Column,
                        padding: UiRect::all(Val::Px(6.0)),
                        row_gap: Val::Px(3.0),
                        ..default()
                    },
                    BackgroundColor(PANEL_BG),
                ))
                .with_children(|card| {
                    card.spawn((
                        Text::new(verb),
                        TextFont::from_font_size(13.0),
                        TextColor(INK),
                    ));
                    spawn_progress(
                        card,
                        "",
                        item.started_at,
                        item.completes_at,
                        Color::srgb(0.9, 0.7, 0.25),
                    );
                });
        }
    });
}

/// How long a toast stays on the chip.
const TOAST_SECS: f32 = 6.0;

fn update_status(
    time: Res<Time>,
    session: Res<Session>,
    compact: Res<Compact>,
    mut text: Query<&mut Text, With<StatusText>>,
    mut chip: Query<&mut BackgroundColor, With<StatusChip>>,
    mut seen: Local<(Option<String>, f32)>,
) {
    let s = &session.state;
    let now = time.elapsed_secs();
    if seen.0 != s.message {
        *seen = (s.message.clone(), now);
    }
    // a toast sits on a dark gold chip for a few seconds
    let toast = s.message.clone().filter(|_| now - seen.1 < TOAST_SECS);
    if let Ok(mut background) = chip.single_mut() {
        background.0 = if toast.is_some() {
            Color::srgba(0.36, 0.24, 0.08, 0.95)
        } else {
            Color::NONE
        };
    }
    if let Ok(mut text) = text.single_mut() {
        text.0 = match (toast, compact.0) {
            (Some(message), _) => message,
            (None, true) => String::new(),
            (None, false) => format!("{} - {}", s.username, s.status),
        };
    }
}

/// Drag over a scrollable panel (or turn the wheel) to scroll it. The press belongs to the interface, so the map
/// does not move; a drag longer than a tap never presses a button either.
#[allow(clippy::too_many_arguments)]
fn scroll_panels(
    mouse: Res<ButtonInput<MouseButton>>,
    touches: Res<Touches>,
    wheel: Res<bevy::input::mouse::AccumulatedMouseScroll>,
    window: Query<&Window, With<bevy::window::PrimaryWindow>>,
    ui_scale: Res<UiScale>,
    mut panels: Query<
        (
            Entity,
            &ComputedNode,
            &UiGlobalTransform,
            &mut ScrollPosition,
        ),
        With<Scrollable>,
    >,
    mut drag: Local<Option<(Entity, Vec2)>>,
) {
    let Ok(window) = window.single() else {
        return;
    };
    let touch = touches.iter().next();
    let Some(pos) = touch
        .map(|t| t.position())
        .or_else(|| window.cursor_position())
    else {
        *drag = None;
        return;
    };
    let physical = pos * window.scale_factor();
    // the smallest scrollable panel under the pointer
    let under = panels
        .iter()
        .filter(|(_, node, transform, _)| node.contains_point(**transform, physical))
        .min_by(|a, b| {
            let (a, b) = (a.1.size(), b.1.size());
            (a.x * a.y).total_cmp(&(b.x * b.y))
        })
        .map(|(e, ..)| e);
    let started =
        mouse.just_pressed(MouseButton::Left) || touches.iter_just_pressed().next().is_some();
    let held = mouse.pressed(MouseButton::Left) || touch.is_some();
    if started {
        *drag = under.map(|e| (e, pos));
    }
    if !held {
        *drag = None;
    }
    let mut delta = 0.0;
    if let Some((e, last)) = *drag {
        delta = last.y - pos.y;
        *drag = Some((e, pos));
    } else if let Some(e) = under
        && wheel.delta.y != 0.0
    {
        *drag = None;
        delta = -wheel.delta.y * 24.0;
        let _ = e;
    }
    let target = drag.map(|(e, _)| e).or(under);
    if delta == 0.0 {
        return;
    }
    if let Some(target) = target
        && let Ok((_, node, _, mut scroll)) = panels.get_mut(target)
    {
        let overflow =
            (node.content_size().y - node.size().y).max(0.0) * node.inverse_scale_factor();
        scroll.y = (scroll.y + delta / ui_scale.0.max(0.1)).clamp(0.0, overflow);
    }
}
