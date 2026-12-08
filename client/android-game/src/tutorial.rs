//! The walkthrough: a short guided start. A card at the top says what to do, a pulsing ring (a button, the town
//! hall or a tree) shows where, and each step ends by itself when the game state shows it was done, not when a
//! tap lands. Progress is saved on the server (`tutorial_step`), so a reinstall resumes it; Skip is always there.
//!
//! 1 send a builder out of the town hall, 2 have it chop a tree, 3 open the Build menu, 4 start a building,
//! 5 collect, 6 done: then the name card and the first rewards.

use bevy::prelude::*;

use crate::{
    api::{Api, Command, Session},
    art::{self, GROUND_Y},
    hud::HudRect,
    namescreen::NamePrompt,
    theme,
    ui::{Action, BAR_H, DIM, INK, Tappable},
    workers::{Crew, PropRef},
    world::tile_pos,
};
use tol_core::props::PropClass;

const LAST_STEP: u8 = 6;

/// A button the walkthrough can point at.
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    None,
    Build,
    Collect,
    Builders,
}

impl Target {
    #[must_use]
    pub fn of(action: Action) -> Self {
        match action {
            Action::OpenBuild => Self::Build,
            Action::Collect => Self::Collect,
            Action::FreeWorker => Self::Builders,
            _ => Self::None,
        }
    }
}

#[derive(Resource, Default)]
pub struct Tutorial {
    pub active: bool,
    step: u8,
    /// What the game looked like when the step began.
    base_harvests: u64,
    base_buildings: usize,
    /// Things the player did that the state does not show.
    pub menu_opened: bool,
    pub collected: bool,
    rewards_asked: bool,
}

#[derive(Component)]
struct CardRoot;
#[derive(Component)]
struct RingNode;

pub struct TutorialPlugin;

impl Plugin for TutorialPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Tutorial>().add_systems(
            Update,
            (dev_start, advance, build_card, highlight, rewards).chain(),
        );
    }
}

/// `TOL_TUTORIAL=n` starts the walkthrough at step n once the game has loaded (for checking each card).
fn dev_start(
    session: Res<Session>,
    crew: Res<Crew>,
    mut tut: ResMut<Tutorial>,
    mut done: Local<bool>,
) {
    if *done || session.state.economy.is_none() || crew.members.is_empty() {
        return;
    }
    *done = true;
    if let Some(n) = std::env::var("TOL_TUTORIAL")
        .ok()
        .and_then(|v| v.parse::<u8>().ok())
    {
        tut.active = true;
        tut.step = n.clamp(1, LAST_STEP);
        begin_step(&session, &mut tut);
    }
}

fn title_and_text(step: u8) -> (&'static str, &'static str) {
    match step {
        1 => (
            "Meet your builders",
            "Tap your Town Hall, then tap a builder to send them out.",
        ),
        2 => (
            "Gather wood",
            "Tap a tree, then press Chop. Your builder walks over, chops it and carries the wood home.",
        ),
        3 => ("Open the Build menu", "Tap Build."),
        4 => (
            "Raise a building",
            "Pick a Farm, tap free land next to your Town Hall, then tap that tile again to place it.",
        ),
        5 => (
            "Collect your goods",
            "Tap Collect to gather what your settlement has made.",
        ),
        _ => (
            "You're ready!",
            "Your builder finishes the building by itself. Next: choose your name.",
        ),
    }
}

/// Start (or resume) the walkthrough when the player taps Play; ask for the name otherwise.
pub fn on_play(session: &Session, api: &Api, tut: &mut Tutorial, name: &mut NamePrompt) {
    let Some(profile) = &session.state.profile else {
        return;
    };
    let built = session
        .state
        .economy
        .as_ref()
        .map_or(0, |e| e.buildings.len());
    if profile.tutorial_step >= 100 {
        crate::namescreen::ask_if_unnamed(session, name);
        return;
    }
    // someone who is already well into the game does not need the walkthrough
    if built >= 3 {
        api.send(Command::TutorialStep { step: 100 });
        crate::namescreen::ask_if_unnamed(session, name);
        return;
    }
    tut.active = true;
    tut.step = u8::try_from(profile.tutorial_step)
        .unwrap_or(1)
        .clamp(1, LAST_STEP);
    begin_step(session, tut);
}

fn begin_step(session: &Session, tut: &mut Tutorial) {
    tut.base_harvests = session.state.harvest_seq;
    tut.base_buildings = session
        .state
        .economy
        .as_ref()
        .map_or(0, |e| e.buildings.len());
}

/// Run the walkthrough again from the start (nothing is saved or rewarded twice).
pub fn replay(session: &Session, tut: &mut Tutorial) {
    tut.active = true;
    tut.step = 1;
    tut.menu_opened = false;
    tut.collected = false;
    begin_step(session, tut);
}

/// Jump to the next step (the last step's button finishes instead).
pub fn next(session: &Session, api: &Api, tut: &mut Tutorial, name: &mut NamePrompt) {
    if tut.step >= LAST_STEP {
        finish(session, api, tut, name);
        return;
    }
    tut.step += 1;
    begin_step(session, tut);
    api.send(Command::TutorialStep {
        step: i16::from(tut.step),
    });
}

/// End the walkthrough (finished or skipped): remember it and ask for the name.
pub fn finish(session: &Session, api: &Api, tut: &mut Tutorial, name: &mut NamePrompt) {
    tut.active = false;
    api.send(Command::TutorialStep { step: 100 });
    crate::namescreen::ask_if_unnamed(session, name);
}

fn advance(session: Res<Session>, api: Res<Api>, crew: Res<Crew>, mut tut: ResMut<Tutorial>) {
    if !tut.active {
        return;
    }
    let s = &session.state;
    let done = match tut.step {
        1 => crew.members.iter().any(|m| m.outside()),
        2 => s.harvest_seq > tut.base_harvests,
        3 => tut.menu_opened,
        4 => s.economy.as_ref().is_some_and(|e| {
            e.queue
                .iter()
                .any(|i| i.kind == tol_model::QueueKind::Build)
                || e.buildings.len() > tut.base_buildings
        }),
        5 => tut.collected,
        _ => false,
    };
    if done {
        tut.step += 1;
        begin_step(&session, &mut tut);
        api.send(Command::TutorialStep {
            step: i16::from(tut.step),
        });
    }
}

/// The card at the top: rebuilt when the step changes.
fn build_card(
    mut commands: Commands,
    tut: Res<Tutorial>,
    cards: Query<Entity, With<CardRoot>>,
    mut shown: Local<Option<(bool, u8)>>,
) {
    let key = (tut.active, tut.step);
    if *shown == Some(key) {
        return;
    }
    *shown = Some(key);
    for e in &cards {
        commands.entity(e).despawn();
    }
    if !tut.active {
        return;
    }
    let (title, text) = title_and_text(tut.step);
    let last = tut.step >= LAST_STEP;
    commands
        .spawn((
            CardRoot,
            GlobalZIndex(400),
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(BAR_H + 8.0),
                width: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                ..default()
            },
        ))
        .with_children(|row| {
            row.spawn((
                HudRect,
                theme::panel(),
                Node {
                    width: Val::Px(380.0),
                    max_width: Val::Percent(70.0),
                    padding: UiRect::axes(Val::Px(26.0), Val::Px(22.0)),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(4.0),
                    ..default()
                },
            ))
            .with_children(|card| {
                card.spawn(Node {
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    ..default()
                })
                .with_children(|head| {
                    head.spawn((
                        Text::new(title),
                        TextFont::from_font_size(18.0),
                        TextColor(Color::srgb(0.93, 0.74, 0.30)),
                    ));
                    head.spawn((
                        Text::new(format!("{}/{}", tut.step, LAST_STEP)),
                        TextFont::from_font_size(12.0),
                        TextColor(DIM),
                    ));
                });
                card.spawn((
                    Text::new(text),
                    TextFont::from_font_size(14.0),
                    TextColor(INK),
                ));
                card.spawn(Node {
                    margin: UiRect::top(Val::Px(6.0)),
                    column_gap: Val::Px(10.0),
                    align_items: AlignItems::Center,
                    align_self: AlignSelf::FlexEnd,
                    ..default()
                })
                .with_children(|row| {
                    if !last {
                        row.spawn((
                            Tappable {
                                action: Action::TutorialSkip,
                                enabled: true,
                            },
                            Node {
                                padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)),
                                ..default()
                            },
                        ))
                        .with_child((
                            Text::new("Skip tutorial"),
                            TextFont::from_font_size(12.0),
                            TextColor(DIM),
                        ));
                    }
                    row.spawn((
                        Tappable {
                            action: Action::TutorialNext,
                            enabled: true,
                        },
                        theme::button(true),
                        Node {
                            padding: UiRect::axes(Val::Px(18.0), Val::Px(5.0)),
                            ..default()
                        },
                    ))
                    .with_child((
                        Text::new(if last { "Continue" } else { "Next" }),
                        TextFont::from_font_size(14.0),
                        TextColor(INK),
                    ));
                });
            });
        });
}

/// A pulsing ring around the thing to do: a button, the town hall or the nearest tree.
#[allow(clippy::too_many_arguments)]
fn highlight(
    mut commands: Commands,
    time: Res<Time>,
    tut: Res<Tutorial>,
    session: Res<Session>,
    crew: Res<Crew>,
    mut gizmos: Gizmos,
    targets: Query<(&Target, &ComputedNode, &UiGlobalTransform)>,
    props: Query<(&art::Prop, &Visibility)>,
    mut ring: Query<(Entity, &mut Node, &mut BorderColor), With<RingNode>>,
) {
    let pulse = 0.5 + 0.5 * (time.elapsed_secs() * 4.0).sin();
    let want_ui = match (tut.active, tut.step) {
        (true, 3) => Target::Build,
        (true, 5) => Target::Collect,
        (true, 1) if crew.members.iter().all(|m| !m.outside()) => Target::None,
        _ => Target::None,
    };
    // UI target: one border node moved over the button
    let rect = (want_ui != Target::None)
        .then(|| {
            targets
                .iter()
                .find(|(t, ..)| **t == want_ui)
                .map(|(_, node, transform)| {
                    let inv = node.inverse_scale_factor();
                    let size = node.size() * inv;
                    let centre = transform.translation * inv;
                    (centre - size / 2.0, size)
                })
        })
        .flatten();
    match (rect, ring.single_mut()) {
        (Some((pos, size)), Ok((_, mut node, mut border))) => {
            let grow = 3.0 + 3.0 * pulse;
            node.left = Val::Px(pos.x - grow);
            node.top = Val::Px(pos.y - grow);
            node.width = Val::Px(size.x + grow * 2.0);
            node.height = Val::Px(size.y + grow * 2.0);
            *border = BorderColor::all(Color::srgba(1.0, 0.9, 0.35, 0.6 + 0.4 * pulse));
        }
        (Some(_), Err(_)) => {
            commands.spawn((
                RingNode,
                GlobalZIndex(350),
                Node {
                    position_type: PositionType::Absolute,
                    border: UiRect::all(Val::Px(3.0)),
                    ..default()
                },
                BorderColor::all(Color::srgb(1.0, 0.9, 0.35)),
            ));
        }
        (None, Ok((e, ..))) => commands.entity(e).despawn(),
        (None, Err(_)) => {}
    }
    // world target
    if !tut.active {
        return;
    }
    let world_target = match tut.step {
        1 if crew.members.iter().all(|m| !m.outside()) => session
            .state
            .home
            .map(|h| tile_pos(h) + Vec2::new(0.0, 24.0)),
        2 => props
            .iter()
            .filter(|(_, v)| **v != Visibility::Hidden)
            .map(|(p, _)| PropRef::of(p))
            .filter(|p| p.class == PropClass::Tree)
            .min_by(|a, b| {
                a.pos
                    .distance(crew.door())
                    .total_cmp(&b.pos.distance(crew.door()))
            })
            .map(|p| p.pos + Vec2::new(0.0, 8.0)),
        _ => None,
    };
    if let Some(at) = world_target {
        let r = 18.0 + 4.0 * pulse;
        let colour = Color::srgba(1.0, 0.9, 0.35, 0.6 + 0.4 * pulse);
        let points: Vec<Vec2> = (0..=24)
            .map(|k| {
                let a = k as f32 / 24.0 * std::f32::consts::TAU;
                at + Vec2::new(a.cos() * r, a.sin() * r * GROUND_Y)
            })
            .collect();
        for pair in points.windows(2) {
            gizmos.line_2d(pair[0], pair[1], colour);
        }
        // an arrow bobbing above it
        let tip = at + Vec2::new(0.0, 62.0 + 6.0 * pulse);
        gizmos.line_2d(tip, tip + Vec2::new(-8.0, 12.0), colour);
        gizmos.line_2d(tip, tip + Vec2::new(8.0, 12.0), colour);
        gizmos.line_2d(tip, tip + Vec2::new(0.0, 26.0), colour);
    }
}

/// Once the walkthrough is done and the name is chosen, collect the first rewards (quietly, once per run).
fn rewards(session: Res<Session>, api: Res<Api>, mut tut: ResMut<Tutorial>) {
    if tut.active || tut.rewards_asked {
        return;
    }
    let Some(p) = &session.state.profile else {
        return;
    };
    if p.tutorial_step >= 100 && p.name_set && p.claimable > 0 {
        tut.rewards_asked = true;
        for id in ["tutorial", "named"] {
            api.send(Command::ClaimAchievement { id: id.to_owned() });
        }
    }
}
