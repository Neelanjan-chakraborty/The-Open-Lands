//! The look of the interface: brass-edged buttons and dark leather panels drawn in code (see [`Skin`]), plus the
//! title logo and the full-screen backgrounds (Magnific art in `assets/ui`, made by `tools/art/build_ui.py`).

use std::sync::OnceLock;

use bevy::prelude::*;

pub struct Theme {
    pub logo: Handle<Image>,
    pub home: Handle<Image>,
    pub loading: Handle<Image>,
}

static THEME: OnceLock<Theme> = OnceLock::new();

/// Load the interface art (once, at start-up).
pub fn load(assets: Res<AssetServer>) {
    let _ = THEME.set(Theme {
        logo: assets.load("ui/logo.webp"),
        home: assets.load("ui/home.webp"),
        loading: assets.load("ui/loading.webp"),
    });
}

/// The loaded art; `None` only in the very first frame.
pub fn get() -> Option<&'static Theme> {
    THEME.get()
}

/// Brass and leather: the interface is drawn with Bevy UI itself (gradients, borders, rounded corners, soft
/// shadows), so it is sharp at any size and needs no textures. A node gets its look by carrying a [`Skin`].
pub mod palette {
    use bevy::prelude::Color;

    pub const GOLD: Color = Color::srgb(0.84, 0.66, 0.29);
    pub const GOLD_DIM: Color = Color::srgb(0.54, 0.42, 0.20);
    pub const LEATHER_TOP: Color = Color::srgb(0.22, 0.16, 0.12);
    pub const LEATHER_BOTTOM: Color = Color::srgb(0.12, 0.085, 0.06);
    pub const BUTTON_TOP: Color = Color::srgb(0.42, 0.29, 0.15);
    pub const BUTTON_BOTTOM: Color = Color::srgb(0.24, 0.15, 0.07);
    pub const OFF_TOP: Color = Color::srgb(0.27, 0.24, 0.21);
    pub const OFF_BOTTOM: Color = Color::srgb(0.19, 0.17, 0.15);
    pub const OFF_EDGE: Color = Color::srgb(0.36, 0.33, 0.29);
}

/// How a node is dressed: a card or panel, a button (usable or not), or a button in a colour of its own.
#[derive(Component, Clone, Copy, PartialEq)]
#[component(on_insert = skin_inserted)]
pub enum Skin {
    Panel,
    Button { enabled: bool },
    Tinted(Color),
}

fn shade(c: Color, k: f32) -> Color {
    let l = c.to_linear();
    Color::linear_rgb(
        (l.red * k).min(1.0),
        (l.green * k).min(1.0),
        (l.blue * k).min(1.0),
    )
}

impl Skin {
    /// Corner radius, border width, top and bottom colours of the fill, border colour, soft shadow.
    fn look(self) -> (f32, f32, Color, Color, Color, bool) {
        use palette::*;
        match self {
            Self::Panel => (16.0, 2.0, LEATHER_TOP, LEATHER_BOTTOM, GOLD_DIM, true),
            Self::Button { enabled: true } => (10.0, 1.5, BUTTON_TOP, BUTTON_BOTTOM, GOLD, false),
            Self::Button { enabled: false } => (10.0, 1.5, OFF_TOP, OFF_BOTTOM, OFF_EDGE, false),
            Self::Tinted(c) => (10.0, 1.5, shade(c, 0.85), shade(c, 0.45), GOLD, false),
        }
    }

    fn dress(self) -> (BackgroundGradient, BorderColor, BoxShadow) {
        let (_, _, top, bottom, edge, shadow) = self.look();
        (
            BackgroundGradient::from(LinearGradient::to_bottom(vec![
                ColorStop::percent(top, 0.0),
                ColorStop::percent(bottom, 100.0),
            ])),
            BorderColor::all(edge),
            BoxShadow(if shadow {
                vec![ShadowStyle {
                    color: Color::srgba(0.0, 0.0, 0.0, 0.55),
                    x_offset: Val::ZERO,
                    y_offset: Val::Px(4.0),
                    spread_radius: Val::ZERO,
                    blur_radius: Val::Px(18.0),
                }]
            } else {
                Vec::new()
            }),
        )
    }
}

/// The moment a node gets a skin: its corners and border are set right away (no frame without them).
fn skin_inserted(
    mut world: bevy::ecs::world::DeferredWorld,
    context: bevy::ecs::lifecycle::HookContext,
) {
    let Some(skin) = world.get::<Skin>(context.entity).copied() else {
        return;
    };
    let (radius, border, ..) = skin.look();
    if let Some(mut node) = world.get_mut::<Node>(context.entity) {
        node.border = UiRect::all(Val::Px(border));
        node.border_radius = BorderRadius::all(Val::Px(radius));
    }
    world.commands().entity(context.entity).insert(skin.dress());
}

/// A skin that changed after the node was made (a button that became usable) gets its colours again.
pub fn restyle(mut commands: Commands, changed: Query<(Entity, &Skin), Changed<Skin>>) {
    for (entity, skin) in &changed {
        commands.entity(entity).insert(skin.dress());
    }
}

/// A leather-and-brass panel background.
pub fn panel() -> Skin {
    Skin::Panel
}

/// A brass-edged button; one that cannot be used is greyed.
pub fn button(enabled: bool) -> Skin {
    Skin::Button { enabled }
}

/// A button in a colour of its own (the picked tab, a highlighted choice).
pub fn button_tinted(tint: Color) -> Skin {
    Skin::Tinted(tint)
}
