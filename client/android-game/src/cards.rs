//! Cards: the one way a menu opens. A card is centred on the screen over a dimmed, vignetted backdrop; tapping the
//! backdrop (the only way to leave, no Close buttons) or the Back key dismisses it, and only one is open at a time
//! (`ui::exclusive_cards`). The card is a studded, gilded leather plate with generous padding that scrolls when its
//! content is taller than the screen, so nothing ever runs off its edges.

use bevy::prelude::*;

use crate::{
    hud::{HudRect, Scrollable},
    theme,
    theme_art::CARD_BORDER,
    ui::{Action, Tappable},
};

/// Padding inside a card, and the gap between its rows (logical pixels, before the interface scale). The padding
/// clears the plate's gold frame so content never sits on it.
pub const PAD: f32 = 26.0;
pub const GAP: f32 = 12.0;

/// Spawn a backdrop with a card in its middle and return the card (fill it with `with_children`).
///
/// `root` is put on the backdrop (the entity the owner despawns to close the card); tapping the backdrop does
/// `dismiss`. `width` is the card's preferred width; it never exceeds 94% of the screen, nor 90% of its height.
pub fn spawn_card(
    commands: &mut Commands,
    root: impl Bundle,
    dismiss: Action,
    width: f32,
) -> Entity {
    let mut card = Entity::PLACEHOLDER;
    commands
        .spawn((
            root,
            HudRect,
            Tappable {
                action: dismiss,
                enabled: true,
            },
            GlobalZIndex(800),
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(Color::srgba(0.02, 0.015, 0.01, 0.45)),
            // a soft dark vignette gathers the eye on the card in the middle
            BackgroundGradient::from(RadialGradient::new(
                UiPosition::CENTER,
                RadialGradientShape::FarthestCorner,
                vec![
                    ColorStop::percent(Color::srgba(0.0, 0.0, 0.0, 0.0), 0.0),
                    ColorStop::percent(Color::srgba(0.0, 0.0, 0.0, 0.55), 100.0),
                ],
            )),
        ))
        .with_children(|backdrop| {
            let mut plate = backdrop.spawn((
                // a tap on the card itself never reaches the backdrop
                Tappable {
                    action: Action::Noop,
                    enabled: true,
                },
                Scrollable,
                ScrollPosition::default(),
                Node {
                    width: Val::Px(width),
                    max_width: Val::Percent(94.0),
                    max_height: Val::Percent(90.0),
                    padding: UiRect::all(Val::Px(PAD)),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(GAP),
                    overflow: Overflow::scroll_y(),
                    ..default()
                },
                theme::card(),
            ));
            plate.with_children(|plate| {
                // Gleams ride the metal frame only: each is a clipped strip over one straight side, so the light
                // can never touch the leather or spill past the rounded edge of the card.
                let thick = CARD_BORDER;
                let inset = CARD_BORDER * 0.6;
                spawn_gleam(
                    plate,
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(inset),
                        right: Val::Px(inset),
                        top: Val::Px(0.0),
                        height: Val::Px(thick),
                        ..default()
                    },
                    true,
                    0.0,
                );
                spawn_gleam(
                    plate,
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(inset),
                        right: Val::Px(inset),
                        bottom: Val::Px(0.0),
                        height: Val::Px(thick),
                        ..default()
                    },
                    true,
                    0.5,
                );
                spawn_gleam(
                    plate,
                    Node {
                        position_type: PositionType::Absolute,
                        top: Val::Px(inset),
                        bottom: Val::Px(inset),
                        left: Val::Px(0.0),
                        width: Val::Px(thick),
                        ..default()
                    },
                    false,
                    0.25,
                );
                spawn_gleam(
                    plate,
                    Node {
                        position_type: PositionType::Absolute,
                        top: Val::Px(inset),
                        bottom: Val::Px(inset),
                        right: Val::Px(0.0),
                        width: Val::Px(thick),
                        ..default()
                    },
                    false,
                    0.75,
                );
            });
            card = plate.id();
        });
    card
}

/// Spawn one gleam: a strip laid over a frame side, clipped hard to the strip, holding a glow that slides along it.
fn spawn_gleam(parent: &mut ChildSpawnerCommands, mut strip: Node, horizontal: bool, offset: f32) {
    strip.overflow = Overflow::clip();
    parent
        .spawn((theme::Shine::new(offset, horizontal), strip))
        .with_child((
            ImageNode {
                image: theme::shine_image(),
                color: Color::srgba(1.0, 0.92, 0.66, 0.0),
                image_mode: NodeImageMode::Stretch,
                visual_box: VisualBox::BorderBox,
                ..default()
            },
            UiTransform::default(),
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                ..default()
            },
        ));
}
