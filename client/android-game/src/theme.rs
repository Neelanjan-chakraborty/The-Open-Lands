//! The look of the interface: brass-edged buttons, leather side panels and a studded, gilded card. The plates are
//! generated procedurally at start-up (see [`crate::theme_art`]) and drawn as 9-slice images, so they carry real
//! leather grain, soft grunge, a polished gold bevel and brass studs at any size. The title logo and the
//! full-screen backgrounds are Magnific art in `assets/ui` (made by `tools/art/build_ui.py`).

use std::sync::OnceLock;

use bevy::prelude::*;

use crate::theme_art::{self, UiArt};

pub struct Theme {
    pub logo: Handle<Image>,
    pub home: Handle<Image>,
    pub loading: Handle<Image>,
    pub art: UiArt,
}

static THEME: OnceLock<Theme> = OnceLock::new();

/// Load the interface art and generate the procedural plates (once, at start-up).
pub fn load(assets: Res<AssetServer>, mut images: ResMut<Assets<Image>>) {
    let _ = THEME.set(Theme {
        logo: assets.load("ui/logo.webp"),
        home: assets.load("ui/home.webp"),
        loading: assets.load("ui/loading.webp"),
        art: UiArt::generate(&mut images),
    });
}

/// The loaded art; `None` only in the very first frame.
pub fn get() -> Option<&'static Theme> {
    THEME.get()
}

/// How a node is dressed: the showpiece card, an ordinary leather panel, a brass button (usable or not), or a
/// button in a colour of its own.
#[derive(Component, Clone, Copy, PartialEq)]
#[component(on_insert = skin_inserted)]
pub enum Skin {
    Card,
    Panel,
    Button { enabled: bool },
    Tinted(Color),
}

fn soft_shadow(blur: f32, offset: f32) -> ShadowStyle {
    ShadowStyle {
        color: Color::srgba(0.0, 0.0, 0.0, 0.6),
        x_offset: Val::ZERO,
        y_offset: Val::Px(offset),
        spread_radius: Val::ZERO,
        blur_radius: Val::Px(blur),
    }
}

impl Skin {
    /// Corner radius and the soft drop shadow (the gold frame is baked into the plate).
    fn look(self) -> (f32, Option<ShadowStyle>) {
        match self {
            Self::Card => (theme_art::CARD_RADIUS, Some(soft_shadow(22.0, 7.0))),
            Self::Panel => (theme_art::PANEL_RADIUS, Some(soft_shadow(14.0, 4.0))),
            Self::Button { .. } | Self::Tinted(_) => (theme_art::BUTTON_RADIUS, None),
        }
    }

    /// The 9-slice plate, its inset, the tint and whether it tiles (panels) or stretches (small buttons).
    fn plate(self) -> (Handle<Image>, f32, Color, bool) {
        let art = get().map(|t| &t.art);
        let handle = |pick: fn(&UiArt) -> Handle<Image>| art.map_or_else(Handle::default, pick);
        match self {
            Self::Card => (
                handle(|a| a.card.clone()),
                theme_art::CARD_BORDER,
                Color::WHITE,
                true,
            ),
            Self::Panel => (
                handle(|a| a.panel.clone()),
                theme_art::PANEL_BORDER,
                Color::WHITE,
                true,
            ),
            Self::Button { enabled: true } => (
                handle(|a| a.button.clone()),
                theme_art::BUTTON_BORDER,
                Color::WHITE,
                false,
            ),
            Self::Button { enabled: false } => (
                handle(|a| a.button.clone()),
                theme_art::BUTTON_BORDER,
                Color::srgb(0.50, 0.50, 0.52),
                false,
            ),
            Self::Tinted(c) => (
                handle(|a| a.button.clone()),
                theme_art::BUTTON_BORDER,
                c,
                false,
            ),
        }
    }

    fn dress(self) -> (ImageNode, BoxShadow) {
        let (image, inset, color, tiles) = self.plate();
        let scale = if tiles {
            SliceScaleMode::Tile { stretch_value: 1.0 }
        } else {
            SliceScaleMode::Stretch
        };
        let image = ImageNode {
            image,
            color,
            image_mode: NodeImageMode::Sliced(TextureSlicer {
                border: BorderRect::all(inset),
                center_scale_mode: scale,
                sides_scale_mode: scale,
                max_corner_scale: 1.0,
            }),
            visual_box: VisualBox::BorderBox,
            ..default()
        };
        let (_, shadow) = self.look();
        (image, BoxShadow(shadow.into_iter().collect()))
    }
}

/// The moment a node gets a skin: its corners are set right away (no frame without them).
fn skin_inserted(
    mut world: bevy::ecs::world::DeferredWorld,
    context: bevy::ecs::lifecycle::HookContext,
) {
    let Some(skin) = world.get::<Skin>(context.entity).copied() else {
        return;
    };
    let (radius, _) = skin.look();
    if let Some(mut node) = world.get_mut::<Node>(context.entity) {
        node.border = UiRect::all(Val::Px(0.0));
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

/// A leather panel: dark grain, fine grunge and a thin gold edge.
pub fn panel() -> Skin {
    Skin::Panel
}

/// The showpiece card: a thick gold frame with brass studs around a dark leather field.
pub fn card() -> Skin {
    Skin::Card
}

/// A brass-edged button; one that cannot be used is greyed.
pub fn button(enabled: bool) -> Skin {
    Skin::Button { enabled }
}

/// A button in a colour of its own (the picked tab, a highlighted choice).
pub fn button_tinted(tint: Color) -> Skin {
    Skin::Tinted(tint)
}

/// The glow texture swept along a card's metal frame (`cards::spawn_card`).
pub fn shine_image() -> Handle<Image> {
    get().map_or_else(Handle::default, |t| t.art.shine.clone())
}

/// A golden gleam that runs along one straight side of a card's metal frame. It lives inside a clipped strip laid
/// exactly over the frame, so it can never spill onto the leather or past the card.
#[derive(Component)]
pub struct Shine {
    t: f32,
    offset: f32,
    horizontal: bool,
}

impl Shine {
    pub fn new(offset: f32, horizontal: bool) -> Self {
        Self {
            t: 0.0,
            offset: offset.rem_euclid(1.0),
            horizontal,
        }
    }
}

/// Slide each gleam along its edge, fading in and out so it appears to catch the metal rather than slide under a
/// hard cut. The glow node is the full size of its clipped strip; a percentage translation moves it a whole edge.
pub fn animate_shine(
    time: Res<Time>,
    mut glints: Query<(&mut UiTransform, &mut ImageNode, &mut Shine)>,
) {
    let dt = time.delta_secs();
    for (mut transform, mut image, mut shine) in &mut glints {
        shine.t += dt;
        let period = 6.5;
        let phase = (shine.t / period + shine.offset).fract();
        let sweep = (phase / 0.30).clamp(0.0, 1.0);
        let pos = -1.0 + 2.0 * sweep;
        transform.translation = if shine.horizontal {
            Val2::percent(pos * 100.0, 0.0)
        } else {
            Val2::percent(0.0, pos * 100.0)
        };
        let envelope = (std::f32::consts::PI * sweep).sin().max(0.0);
        image.color = Color::srgba(1.0, 0.92, 0.66, 0.5 * envelope);
    }
}
