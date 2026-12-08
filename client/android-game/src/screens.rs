//! The loading page and the home screen: painted full-screen art with the title and, on the home screen, a Play
//! button. The game loads behind them; the loading page ends when the account, the economy and the terrain art
//! are ready, the home screen when Play is tapped. A scripted screenshot run (or a dev flag) skips them.

use bevy::{prelude::*, window::PrimaryWindow};

use crate::{
    api::Session,
    bake::Bake,
    hud::HudRect,
    theme,
    ui::{Action, DIM, INK, Tappable},
};

/// Where the player is: waiting for the game to load, at the home screen, or playing.
#[derive(Resource, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Loading,
    Home,
    Playing,
}

/// Shown at least this long, so the page never just flashes.
const MIN_LOADING_SECS: f32 = 1.4;
const ART_ASPECT: f32 = 1280.0 / 714.0;
const TIPS: [&str; 5] = [
    "Tap a builder in the town hall to send it out to work.",
    "Builders carry wood, stone, gold and food home and keep going.",
    "Hold a building for half a second to pick it up and move it.",
    "Barracks, archery ranges and stables train your troops.",
    "Every starter camp has all four resources within reach.",
];

#[derive(Component)]
struct ScreenRoot;
/// The painted backdrop, resized to cover the window.
#[derive(Component)]
struct Backdrop;
#[derive(Component)]
struct ProgressFill;
#[derive(Component)]
struct TipText;

pub struct ScreensPlugin;

impl Plugin for ScreensPlugin {
    fn build(&self, app: &mut App) {
        let start = match std::env::var("TOL_SCREEN").as_deref() {
            Ok("home") => Screen::Home,
            Ok("loading") => Screen::Loading,
            _ if std::env::var_os("TOL_SCREENSHOT").is_some()
                || std::env::var_os("TOL_SKIP_HOME").is_some() =>
            {
                Screen::Playing
            }
            _ => Screen::Loading,
        };
        app.insert_resource(start)
            .add_systems(Update, (build_screen, advance, fit_cover, animate).chain());
    }
}

fn logo(parent: &mut ChildSpawnerCommands, width: f32) {
    if let Some(t) = theme::get() {
        parent.spawn((
            ImageNode::new(t.logo.clone()),
            Node {
                width: Val::Px(width),
                aspect_ratio: Some(880.0 / 231.0),
                ..default()
            },
        ));
    }
}

/// Build the page for the current screen whenever it changes.
fn build_screen(
    mut commands: Commands,
    screen: Res<Screen>,
    session: Res<Session>,
    roots: Query<Entity, With<ScreenRoot>>,
    mut shown: Local<Option<Screen>>,
) {
    let google_ready = session.state.google_enabled;
    if *shown == Some(*screen) {
        return;
    }
    *shown = Some(*screen);
    for e in &roots {
        commands.entity(e).despawn();
    }
    let Some(t) = theme::get() else {
        *shown = None;
        return;
    };
    if *screen == Screen::Playing {
        return;
    }
    let image = if *screen == Screen::Home {
        t.home.clone()
    } else {
        t.loading.clone()
    };
    commands
        .spawn((
            ScreenRoot,
            HudRect,
            GlobalZIndex(1000),
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                overflow: Overflow::clip(),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                padding: UiRect::axes(Val::Px(24.0), Val::Px(20.0)),
                ..default()
            },
            BackgroundColor(Color::srgb(0.05, 0.06, 0.05)),
        ))
        .with_children(|root| {
            root.spawn((
                Backdrop,
                ImageNode::new(image),
                Node {
                    position_type: PositionType::Absolute,
                    ..default()
                },
            ));
            // the title
            root.spawn(Node {
                margin: UiRect::top(Val::Px(8.0)),
                ..default()
            })
            .with_children(|top| {
                logo(
                    top,
                    if *screen == Screen::Home {
                        430.0
                    } else {
                        300.0
                    },
                )
            });
            if *screen == Screen::Home {
                root.spawn(Node {
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    row_gap: Val::Px(10.0),
                    margin: UiRect::bottom(Val::Px(24.0)),
                    ..default()
                })
                .with_children(|bottom| {
                    bottom
                        .spawn((
                            Tappable {
                                action: Action::Play,
                                enabled: true,
                            },
                            theme::button(true),
                            Node {
                                width: Val::Px(230.0),
                                height: Val::Px(62.0),
                                justify_content: JustifyContent::Center,
                                align_items: AlignItems::Center,
                                ..default()
                            },
                        ))
                        .with_child((
                            Text::new("Play"),
                            TextFont::from_font_size(26.0),
                            TextColor(INK),
                        ));
                    if google_ready {
                        bottom
                            .spawn((
                                Tappable {
                                    action: Action::GoogleSignIn,
                                    enabled: true,
                                },
                                Node {
                                    padding: UiRect::axes(Val::Px(12.0), Val::Px(4.0)),
                                    ..default()
                                },
                            ))
                            .with_child((
                                Text::new("Sign in with Google Play Games"),
                                TextFont::from_font_size(13.0),
                                TextColor(Color::srgb(0.96, 0.92, 0.80)),
                            ));
                    }
                    bottom.spawn((
                        Text::new("Build a settlement. Claim the open lands."),
                        TextFont::from_font_size(14.0),
                        TextColor(Color::srgb(0.96, 0.92, 0.80)),
                    ));
                });
            } else {
                root.spawn(Node {
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    row_gap: Val::Px(8.0),
                    margin: UiRect::bottom(Val::Px(26.0)),
                    width: Val::Percent(70.0),
                    ..default()
                })
                .with_children(|bottom| {
                    bottom.spawn((
                        TipText,
                        Text::new(TIPS[0]),
                        TextFont::from_font_size(15.0),
                        TextColor(Color::srgb(0.96, 0.92, 0.80)),
                    ));
                    bottom
                        .spawn((
                            Node {
                                width: Val::Percent(100.0),
                                height: Val::Px(10.0),
                                padding: UiRect::all(Val::Px(2.0)),
                                ..default()
                            },
                            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.65)),
                        ))
                        .with_child((
                            ProgressFill,
                            Node {
                                width: Val::Percent(4.0),
                                height: Val::Percent(100.0),
                                ..default()
                            },
                            BackgroundColor(Color::srgb(0.93, 0.74, 0.30)),
                        ));
                    bottom.spawn((
                        Text::new("Loading..."),
                        TextFont::from_font_size(12.0),
                        TextColor(DIM),
                    ));
                });
            }
        });
}

/// How far the game is from ready (0 to 1), and whether it is.
fn readiness(session: &Session, bake: &Bake) -> f32 {
    let s = &session.state;
    let mut got = 0.08;
    if s.signed_in {
        got += 0.3;
    }
    if s.economy.is_some() {
        got += 0.32;
    }
    if bake.ready() {
        got += 0.3;
    }
    got
}

/// Loading ends (into the home screen) once everything is ready; the bar and tips follow along.
fn advance(
    time: Res<Time>,
    session: Res<Session>,
    bake: Res<Bake>,
    mut screen: ResMut<Screen>,
    mut fill: Query<&mut Node, With<ProgressFill>>,
    mut tip: Query<&mut Text, With<TipText>>,
    mut since: Local<f32>,
) {
    if *screen != Screen::Loading {
        *since = 0.0;
        return;
    }
    *since += time.delta_secs();
    let ready = readiness(&session, &bake);
    if let Ok(mut node) = fill.single_mut() {
        // never backwards, and creeping while it waits for the slowest part
        let shown = (ready.min(0.98) * 100.0).max(4.0);
        node.width = Val::Percent(shown);
    }
    if let Ok(mut text) = tip.single_mut() {
        let i = (*since / 3.5) as usize % TIPS.len();
        if text.0 != TIPS[i] {
            text.0 = TIPS[i].to_owned();
        }
    }
    let done = ready >= 0.999 && session.state.economy.is_some();
    // a held loading screen (TOL_SCREEN=loading) stays for checking the page
    if done && *since >= MIN_LOADING_SECS && std::env::var("TOL_SCREEN").as_deref() != Ok("loading")
    {
        *screen = Screen::Home;
    }
}

/// Make the painted backdrop cover the whole window without stretching it.
fn fit_cover(
    window: Query<&Window, With<PrimaryWindow>>,
    ui_scale: Res<UiScale>,
    mut backdrop: Query<&mut Node, With<Backdrop>>,
) {
    let (Ok(window), Ok(mut node)) = (window.single(), backdrop.single_mut()) else {
        return;
    };
    let (w, h) = (
        window.width() / ui_scale.0.max(0.1),
        window.height() / ui_scale.0.max(0.1),
    );
    let (bw, bh) = if w / h > ART_ASPECT {
        (w, w / ART_ASPECT)
    } else {
        (h * ART_ASPECT, h)
    };
    node.width = Val::Px(bw);
    node.height = Val::Px(bh);
    node.left = Val::Px((w - bw) / 2.0);
    node.top = Val::Px((h - bh) / 2.0);
}

/// A slow breathing of the loading page's bar colour: it is alive while it waits.
fn animate(time: Res<Time>, mut fill: Query<&mut BackgroundColor, With<ProgressFill>>) {
    if let Ok(mut c) = fill.single_mut() {
        let k = 0.9 + 0.1 * (time.elapsed_secs() * 3.0).sin();
        c.0 = Color::srgb(0.93 * k, 0.74 * k, 0.30 * k);
    }
}
