//! Share the profile: a painted card (name, title, avatar, standing, known-for) is laid out with the same UI as the
//! rest of the game, shown over the whole screen for a moment, captured as a screenshot, saved as a PNG and handed to
//! Android's share sheet together with a line of text. On the desktop the PNG is saved and its path shown.

use bevy::{
    prelude::*,
    render::view::screenshot::{Screenshot, save_to_disk},
    window::PrimaryWindow,
};

use crate::{
    api::{Api, Command, Session},
    hud::Icons,
    menu::AVATARS,
    theme,
};

const W: u32 = 1200;
const H: u32 = 630;
const GOLD: Color = Color::srgb(0.93, 0.74, 0.30);
const INK: Color = Color::srgb(0.96, 0.92, 0.80);
const DIM: Color = Color::srgb(0.78, 0.72, 0.60);

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Phase {
    #[default]
    Idle,
    Starting,
    Rendering,
    Saving,
}

#[derive(Resource, Default)]
pub struct Share {
    phase: Phase,
    frames: u32,
    parts: Vec<Entity>,
    path: std::path::PathBuf,
    text: String,
}

/// Ask for a share (done by the next `drive`).
pub fn start(share: &mut Share) {
    if share.phase == Phase::Idle {
        share.phase = Phase::Starting;
    }
}

pub struct SharePlugin;

impl Plugin for SharePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Share>()
            .add_systems(Update, (dev_trigger, drive).chain());
    }
}

/// `TOL_SHARE=1` makes the card once the game has loaded (for checking it without the menu).
fn dev_trigger(
    time: Res<Time>,
    session: Res<Session>,
    api: Res<Api>,
    mut share: ResMut<Share>,
    mut began: Local<Option<f32>>,
    mut fired: Local<bool>,
) {
    if std::env::var_os("TOL_SHARE").is_none() || session.state.profile.is_none() || *fired {
        return;
    }
    let now = time.elapsed_secs();
    let since = *began.get_or_insert_with(|| {
        api.send(Command::LoadAchievements);
        now
    });
    if now - since > 2.0 {
        *fired = true;
        start(&mut share);
    }
}

/// "I'm Neel in The Open Lands - #3 in territory, 24 tiles. Come and play!"
fn share_text(session: &Session) -> String {
    let s = &session.state;
    let Some(p) = &s.profile else {
        return "Come and play The Open Lands!".to_owned();
    };
    let rank = s
        .social
        .boards
        .first()
        .and_then(|b| b.me.as_ref())
        .map_or(String::new(), |e| format!(" - #{} in territory", e.rank));
    format!(
        "I'm {} in The Open Lands{rank}, {} tiles and {} buildings. Come and play!",
        if p.name_set {
            &p.display_name
        } else {
            "a settler"
        },
        p.stats.tiles,
        p.stats.buildings_built
    )
}

#[allow(clippy::too_many_arguments)]
fn drive(
    mut commands: Commands,
    mut share: ResMut<Share>,
    session: Res<Session>,
    api: Res<Api>,
    icons: Res<Icons>,
    ui_scale: Res<UiScale>,
    window: Query<&Window, With<PrimaryWindow>>,
) {
    match share.phase {
        Phase::Idle => {}
        Phase::Starting => {
            let (Some(profile), Ok(window)) = (&session.state.profile, window.single()) else {
                share.phase = Phase::Idle;
                return;
            };
            // the card is laid out in 1200x630 units and scaled to fit the screen (the UI scale shrinks everything,
            // so grow it back)
            let ui = ui_scale.0.max(0.1);
            let k = (window.width() / ui / W as f32).min(window.height() / ui / H as f32);
            let root = card(&mut commands, k, &session, profile, &icons);
            share.parts = vec![root];
            share.path = crate::api::data_dir().join("profile-card.png");
            let _ = std::fs::remove_file(&share.path);
            share.text = share_text(&session);
            share.phase = Phase::Rendering;
            share.frames = 0;
        }
        Phase::Rendering => {
            share.frames += 1;
            // a few frames to lay the card out and draw it
            if share.frames >= 5 {
                let path = share.path.clone();
                commands
                    .spawn(Screenshot::primary_window())
                    .observe(save_to_disk(path));
                share.phase = Phase::Saving;
                share.frames = 0;
            }
        }
        Phase::Saving => {
            share.frames += 1;
            let saved = std::fs::metadata(&share.path).is_ok_and(|m| m.len() > 0);
            if saved && share.frames >= 3 {
                for e in share.parts.drain(..) {
                    commands.entity(e).despawn();
                }
                let shared = crate::native_input::share_image(&share.path, &share.text);
                api.send(Command::Toast {
                    text: if shared {
                        "Choose where to share your card".to_owned()
                    } else {
                        format!("Profile card saved: {}", share.path.display())
                    },
                });
                share.phase = Phase::Idle;
            } else if share.frames > 240 {
                for e in share.parts.drain(..) {
                    commands.entity(e).despawn();
                }
                api.send(Command::Toast {
                    text: "Could not make the profile card".to_owned(),
                });
                share.phase = Phase::Idle;
            }
        }
    }
}

fn text(p: &mut ChildSpawnerCommands, s: impl Into<String>, size: f32, colour: Color, k: f32) {
    p.spawn((
        Text::new(s.into()),
        TextFont::from_font_size(size * k),
        TextColor(colour),
    ));
}

/// The card's UI, rooted at the offscreen camera.
fn card(
    commands: &mut Commands,
    k: f32,
    session: &Session,
    me: &tol_protocol::profile::ProfileResponse,
    icons: &Icons,
) -> Entity {
    let s = &session.state;
    let (sheet, icon) = AVATARS[usize::try_from(me.avatar).unwrap_or(0) % AVATARS.len()];
    let rank = |i: usize| {
        s.social
            .boards
            .get(i)
            .and_then(|b| b.me.as_ref())
            .map_or("-".to_owned(), |e| format!("#{}", e.rank))
    };
    let known: Vec<String> = s
        .achievements
        .iter()
        .filter(|a| a.category == "achievement")
        .map(|a| (a.tiers.iter().filter(|t| t.claimed).count(), a.name.clone()))
        .filter(|(n, _)| *n > 0)
        .map(|(_, name)| name)
        .take(3)
        .collect();
    let backdrop = theme::get().map(|t| (t.home.clone(), t.logo.clone()));
    commands
        .spawn((
            GlobalZIndex(2000),
            crate::hud::HudRect,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                padding: UiRect::axes(Val::Px(44.0 * k), Val::Px(44.0 * k)),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::SpaceBetween,
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(Color::srgb(0.06, 0.05, 0.04)),
        ))
        .with_children(|root| {
            if let Some((home, _)) = &backdrop {
                // the valley behind everything, darkened
                root.spawn((
                    ImageNode::new(home.clone()),
                    Node {
                        position_type: PositionType::Absolute,
                        width: Val::Percent(106.0),
                        aspect_ratio: Some(1280.0 / 714.0),
                        left: Val::Percent(-3.0),
                        top: Val::Px(0.0),
                        ..default()
                    },
                ));
            }
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    left: Val::Px(0.0),
                    top: Val::Px(0.0),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.04, 0.03, 0.02, 0.66)),
            ));
            // who
            root.spawn(Node {
                column_gap: Val::Px(34.0 * k),
                align_items: AlignItems::Center,
                ..default()
            })
            .with_children(|top| {
                top.spawn((
                    Node {
                        padding: UiRect::all(Val::Px(20.0 * k)),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.03, 0.02, 0.01, 0.45)),
                ))
                .with_child(icons.node_sized(sheet, icon, 150.0 * k));
                top.spawn(Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(6.0 * k),
                    ..default()
                })
                .with_children(|c| {
                    text(
                        c,
                        if me.name_set {
                            me.display_name.clone()
                        } else {
                            "A new settler".to_owned()
                        },
                        72.0,
                        INK,
                        k,
                    );
                    if let Some(t) = &me.title {
                        text(c, t.clone(), 32.0, GOLD, k);
                    }
                    if !me.bio.is_empty() {
                        text(c, me.bio.clone(), 24.0, DIM, k);
                    }
                });
            });
            // how they are doing
            root.spawn(Node {
                column_gap: Val::Px(18.0 * k),
                ..default()
            })
            .with_children(|row| {
                for (label, value) in [
                    ("Territory", rank(0)),
                    ("Economy", rank(1)),
                    ("Combat", rank(2)),
                    ("Land", me.stats.tiles.to_string()),
                    ("Buildings", me.stats.buildings_built.to_string()),
                    ("Victories", me.stats.battles_won.to_string()),
                ] {
                    row.spawn((
                        Node {
                            flex_direction: FlexDirection::Column,
                            align_items: AlignItems::Center,
                            padding: UiRect::axes(Val::Px(22.0 * k), Val::Px(14.0 * k)),
                            ..default()
                        },
                        BackgroundColor(Color::srgba(0.03, 0.02, 0.01, 0.55)),
                    ))
                    .with_children(|c| {
                        text(c, value, 44.0, GOLD, k);
                        text(c, label, 20.0, DIM, k);
                    });
                }
            });
            // known for, and the game
            root.spawn(Node {
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::FlexEnd,
                ..default()
            })
            .with_children(|bottom| {
                text(
                    bottom,
                    if known.is_empty() {
                        "Building a settlement in the open lands".to_owned()
                    } else {
                        format!("Known for: {}", known.join("  -  "))
                    },
                    26.0,
                    INK,
                    k,
                );
                if let Some((_, logo)) = &backdrop {
                    bottom.spawn((
                        ImageNode::new(logo.clone()),
                        Node {
                            width: Val::Px(300.0 * k),
                            aspect_ratio: Some(880.0 / 231.0),
                            ..default()
                        },
                    ));
                }
            });
        })
        .id()
}
