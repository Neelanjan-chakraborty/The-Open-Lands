//! Cards: the one way a menu opens. A card is centred on the screen over a dimmed, vignetted backdrop; tapping the
//! backdrop (the only way to leave, no Close buttons) or the Back key dismisses it, and only one is open at a time
//! (`ui::exclusive_cards`). The card is a leather panel with generous padding that scrolls when its content is
//! taller than the screen, so nothing ever runs off its edges.

use bevy::prelude::*;

use crate::{
    hud::{HudRect, Scrollable},
    ui::{Action, Tappable},
};

/// Padding inside a card, and the gap between its rows (logical pixels, before the interface scale).
pub const PAD: f32 = 20.0;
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
            BackgroundColor(Color::srgba(0.02, 0.015, 0.01, 0.55)),
        ))
        .with_children(|backdrop| {
            card = backdrop
                .spawn((
                    // a tap on the card itself never reaches the backdrop
                    Tappable {
                        action: Action::Noop,
                        enabled: true,
                    },
                    Scrollable,
                    ScrollPosition::default(),
                    Node {
                        width: if width > 0.0 {
                            Val::Px(width)
                        } else {
                            Val::Auto
                        },
                        max_width: Val::Percent(94.0),
                        max_height: Val::Percent(90.0),
                        padding: UiRect::all(Val::Px(PAD)),
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(GAP),
                        overflow: Overflow::scroll_y(),
                        ..default()
                    },
                    crate::theme::panel(),
                ))
                .id();
        });
    card
}
