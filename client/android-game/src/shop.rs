//! The building shop: a sheet above the dock with a card for every building (picture, cost, build time). Tapping
//! an affordable card arms the placement ghost and closes the sheet, so the map is free to place on.

use bevy::prelude::*;
use tol_config::EconomyConfig;
use tol_model::{BuildingKind, ResourceKind};

use crate::{
    api::ApiState,
    art::Art,
    hud::{HudRect, Icons},
    ui::{Action, DIM, INK, PANEL_BG, Tappable, button_colour, kind_name, text_line},
};

const GOLD: Color = Color::srgb(0.93, 0.74, 0.30);

/// What a building does, in a few words.
fn blurb(kind: BuildingKind) -> &'static str {
    match kind {
        BuildingKind::Farm => "Grows food",
        BuildingKind::Lumberyard => "Cuts wood",
        BuildingKind::Quarry => "Digs stone",
        BuildingKind::Market => "Earns gold",
        BuildingKind::House => "Houses people",
        BuildingKind::Storehouse => "Stores more",
        BuildingKind::Outpost => "Holds the frontier",
        BuildingKind::Barracks => "Trains spearmen",
        BuildingKind::ArcheryRange => "Trains archers",
        BuildingKind::Stable => "Trains cavalry",
    }
}

fn clock(seconds: i64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// Spawn the sheet. `art` supplies the building pictures (cards without art show only text).
pub fn spawn_shop(
    commands: &mut Commands,
    config: &EconomyConfig,
    state: &ApiState,
    icons: &Icons,
    art: Option<&Art>,
    compact: bool,
) -> Entity {
    let (card_w, picture_h) = if compact {
        (112.0, 46.0)
    } else {
        (146.0, 70.0)
    };
    let have = |kind: ResourceKind| {
        state.economy.as_ref().map_or(0, |e| {
            e.resources
                .iter()
                .find(|r| r.resource == kind)
                .map_or(0, |r| r.amount)
        })
    };
    // A card in the middle of a dimmed screen: tapping the dimmed part closes it (the scrim is a button
    // behind the card; the card itself is a button that does nothing, so taps on it never reach the scrim).
    commands
        .spawn((
            super::ui::PanelRoot,
            HudRect,
            Tappable {
                action: Action::Cancel,
                enabled: true,
            },
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
        ))
        .with_children(|scrim| {
            scrim
                .spawn((
                    Tappable {
                        action: Action::Noop,
                        enabled: true,
                    },
                    crate::hud::Scrollable,
                    ScrollPosition::default(),
                    Node {
                        max_width: Val::Percent(94.0),
                        max_height: Val::Percent(92.0),
                        padding: UiRect::all(Val::Px(10.0)),
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(8.0),
                        overflow: Overflow::scroll_y(),
                        ..default()
                    },
                    BackgroundColor(PANEL_BG),
                ))
                .with_children(|sheet| {
                    sheet
                        .spawn(Node {
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            ..default()
                        })
                        .with_children(|bar| {
                            bar.spawn(Node {
                                column_gap: Val::Px(8.0),
                                align_items: AlignItems::Center,
                                ..default()
                            })
                            .with_children(|t| {
                                t.spawn(icons.node("economy", "build"));
                                t.spawn((
                                    Text::new("Build"),
                                    TextFont::from_font_size(19.0),
                                    TextColor(GOLD),
                                ));
                            });
                            bar.spawn((
                                Tappable {
                                    action: Action::Cancel,
                                    enabled: true,
                                },
                                Node {
                                    padding: UiRect::axes(Val::Px(14.0), Val::Px(5.0)),
                                    ..default()
                                },
                                BackgroundColor(button_colour(true)),
                            ))
                            .with_child((
                                Text::new("Close"),
                                TextFont::from_font_size(14.0),
                                TextColor(INK),
                            ));
                        });
                    sheet
                        .spawn(Node {
                            flex_wrap: FlexWrap::Wrap,
                            column_gap: Val::Px(8.0),
                            row_gap: Val::Px(8.0),
                            ..default()
                        })
                        .with_children(|grid| {
                            for kind in BuildingKind::ALL {
                                let Some(level) = config.building_level(kind, 1) else {
                                    continue;
                                };
                                let cost = &level.cost;
                                let affordable = have(ResourceKind::Food) >= cost.food
                                    && have(ResourceKind::Wood) >= cost.wood
                                    && have(ResourceKind::Stone) >= cost.stone
                                    && have(ResourceKind::Gold) >= cost.gold;
                                grid.spawn((
                                    Tappable {
                                        action: Action::Pick(kind),
                                        enabled: affordable,
                                    },
                                    Node {
                                        width: Val::Px(card_w),
                                        flex_direction: FlexDirection::Column,
                                        align_items: AlignItems::Center,
                                        padding: UiRect::all(Val::Px(6.0)),
                                        row_gap: Val::Px(3.0),
                                        ..default()
                                    },
                                    BackgroundColor(button_colour(affordable)),
                                ))
                                .with_children(|card| {
                                    let portrait = art.and_then(|a| a.building_portrait(kind));
                                    match portrait {
                                        Some((image, rect)) => {
                                            let mut node = ImageNode::new(image);
                                            node.rect = Some(rect);
                                            card.spawn((
                                                node,
                                                Node {
                                                    height: Val::Px(picture_h),
                                                    aspect_ratio: Some(
                                                        rect.width() / rect.height(),
                                                    ),
                                                    ..default()
                                                },
                                            ));
                                        }
                                        None => {
                                            card.spawn(Node {
                                                height: Val::Px(picture_h),
                                                ..default()
                                            });
                                        }
                                    }
                                    text_line(
                                        card,
                                        kind_name(kind),
                                        14.0,
                                        if affordable { INK } else { DIM },
                                    );
                                    if !compact {
                                        text_line(card, blurb(kind), 11.0, DIM);
                                    }
                                    card.spawn(Node {
                                        column_gap: Val::Px(6.0),
                                        flex_wrap: FlexWrap::Wrap,
                                        justify_content: JustifyContent::Center,
                                        ..default()
                                    })
                                    .with_children(|costs| {
                                        for (icon, need, kind) in [
                                            ("food", cost.food, ResourceKind::Food),
                                            ("wood", cost.wood, ResourceKind::Wood),
                                            ("stone", cost.stone, ResourceKind::Stone),
                                            ("gold", cost.gold, ResourceKind::Gold),
                                        ] {
                                            if need <= 0 {
                                                continue;
                                            }
                                            costs
                                                .spawn(Node {
                                                    align_items: AlignItems::Center,
                                                    column_gap: Val::Px(2.0),
                                                    ..default()
                                                })
                                                .with_children(|c| {
                                                    c.spawn(
                                                        icons.node_sized("economy", icon, 16.0),
                                                    );
                                                    text_line(
                                                        c,
                                                        need.to_string(),
                                                        12.0,
                                                        if have(kind) >= need {
                                                            INK
                                                        } else {
                                                            Color::srgb(0.9, 0.45, 0.35)
                                                        },
                                                    );
                                                });
                                        }
                                    });
                                    card.spawn(Node {
                                        align_items: AlignItems::Center,
                                        column_gap: Val::Px(2.0),
                                        ..default()
                                    })
                                    .with_children(|c| {
                                        c.spawn(icons.node_sized("economy", "time", 14.0));
                                        text_line(c, clock(level.build_seconds), 11.0, DIM);
                                    });
                                });
                            }
                        });
                });
        })
        .id()
}
