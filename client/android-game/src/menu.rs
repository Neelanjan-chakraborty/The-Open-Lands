//! The main menu: a full-screen card with Profile, Achievements, Milestones and Settings (and another player's
//! profile, opened from the standings). It opens from the top button of the left rail.

use bevy::prelude::*;
use uuid::Uuid;

use crate::{
    api::{Api, Command, Session},
    hud::{HudRect, Icons, Scrollable},
    namescreen::NamePrompt,
    settings::{Settings, UiSize},
    textinput::{Charset, TextField, spawn_field},
    theme,
    tutorial::Tutorial,
    ui::{Action, DIM, INK, Tappable},
};

const GOLD: Color = Color::srgb(0.93, 0.74, 0.30);
const CARD: Color = Color::srgba(1.0, 1.0, 1.0, 0.07);
const GOOD: Color = Color::srgb(0.55, 0.85, 0.45);
/// A dangerous button must be tapped twice within this long.
const CONFIRM_SECS: f32 = 5.0;

/// The twelve avatars: icons from the three sheets.
pub const AVATARS: [(&str, &str); 12] = [
    ("ui", "kingdom"),
    ("ui", "territory_claim"),
    ("ui", "province"),
    ("ui", "home"),
    ("ui", "map"),
    ("ui", "chronicle"),
    ("military", "army"),
    ("military", "defend"),
    ("military", "attack"),
    ("military", "scout"),
    ("military", "siege"),
    ("military", "alliance"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Profile,
    Achievements,
    Milestones,
    Settings,
    Player,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Danger {
    Switch,
    Delete,
}

/// A tap on something in the menu, waiting for `act` to deal with it.
#[derive(Clone, Copy, PartialEq)]
pub enum MenuAction {
    Open(Tab),
    Close,
    Avatar(i16),
    /// A title by its place in the earned list, or none.
    Title(Option<usize>),
    Claim(usize),
    Size(UiSize),
    ToggleMinimap,
    ToggleTapAgain,
    ReplayTutorial,
    ChangeName,
    SaveBio,
    Share,
    LinkGoogle,
    View(Uuid),
    Danger(Danger),
}

#[derive(Resource, Default)]
pub struct Menu {
    pub tab: Option<Tab>,
    pub click: Option<MenuAction>,
    danger: Option<(Danger, f32)>,
    bio: Option<Entity>,
    viewing: Option<Uuid>,
}

#[derive(Component)]
struct MenuRoot;

pub struct MenuPlugin;

impl Plugin for MenuPlugin {
    fn build(&self, app: &mut App) {
        let start = std::env::var("TOL_MENU_TAB")
            .ok()
            .and_then(|v| match v.as_str() {
                "profile" => Some(Tab::Profile),
                "achievements" => Some(Tab::Achievements),
                "milestones" => Some(Tab::Milestones),
                "settings" => Some(Tab::Settings),
                _ => None,
            });
        app.insert_resource(Menu {
            tab: start,
            ..default()
        })
        .add_systems(Update, (dev_load, act, rebuild).chain());
    }
}

/// `TOL_MENU_TAB=profile|achievements|milestones|settings` opens the menu at start-up (for checking each tab).
fn dev_load(session: Res<Session>, api: Res<Api>, menu: Res<Menu>, mut done: Local<bool>) {
    if !*done && menu.tab.is_some() && session.state.economy.is_some() {
        *done = true;
        api.send(Command::LoadAchievements);
    }
}

/// Open the menu on a tab (and ask for what it shows).
pub fn open(menu: &mut Menu, api: &Api, tab: Tab) {
    menu.tab = Some(tab);
    api.send(Command::LoadAchievements);
}

#[allow(clippy::too_many_arguments)]
fn act(
    time: Res<Time>,
    api: Res<Api>,
    session: Res<Session>,
    mut menu: ResMut<Menu>,
    mut settings: ResMut<Settings>,
    mut tut: ResMut<Tutorial>,
    mut name: ResMut<NamePrompt>,
    mut map: ResMut<crate::minimap::MapOpen>,
    fields: Query<&TextField>,
    mut share: ResMut<crate::share::Share>,
    mut google: ResMut<crate::google::Google>,
) {
    let now = time.elapsed_secs();
    if menu.danger.is_some_and(|(_, at)| now - at > CONFIRM_SECS) {
        menu.danger = None;
    }
    let Some(click) = menu.click.take() else {
        return;
    };
    let profile = session.state.profile.as_ref();
    match click {
        MenuAction::Open(tab) => open(&mut menu, &api, tab),
        MenuAction::Close => {
            menu.tab = None;
            menu.danger = None;
        }
        MenuAction::Avatar(i) => api.send(Command::UpdateProfile {
            avatar: Some(i),
            bio: None,
            title: None,
        }),
        MenuAction::Title(i) => {
            let title = i
                .and_then(|i| profile.and_then(|p| p.titles.get(i).cloned()))
                .unwrap_or_default();
            api.send(Command::UpdateProfile {
                avatar: None,
                bio: None,
                title: Some(title),
            });
        }
        MenuAction::Claim(i) => {
            if let Some(a) = session.state.achievements.get(i) {
                api.send(Command::ClaimAchievement { id: a.id.clone() });
            }
        }
        MenuAction::Size(size) => {
            settings.ui_size = size;
            settings.save();
        }
        MenuAction::ToggleMinimap => {
            settings.minimap_open = !settings.minimap_open;
            map.0 = settings.minimap_open;
            settings.save();
        }
        MenuAction::ToggleTapAgain => {
            settings.tap_again_to_place = !settings.tap_again_to_place;
            settings.save();
        }
        MenuAction::ReplayTutorial => {
            menu.tab = None;
            crate::tutorial::replay(&session, &mut tut);
        }
        MenuAction::ChangeName => {
            menu.tab = None;
            name.open = true;
        }
        MenuAction::SaveBio => {
            if let Some(field) = menu.bio.and_then(|e| fields.get(e).ok()) {
                api.send(Command::UpdateProfile {
                    avatar: None,
                    bio: Some(field.value.clone()),
                    title: None,
                });
            }
        }
        MenuAction::Share => crate::share::start(&mut share),
        MenuAction::LinkGoogle => {
            crate::google::begin(&mut google, &session, &api, crate::google::Intent::Link)
        }
        MenuAction::View(id) => {
            menu.viewing = Some(id);
            menu.tab = Some(Tab::Player);
            api.send(Command::LoadPublic { id });
        }
        MenuAction::Danger(kind) => {
            if menu.danger.is_some_and(|(k, _)| k == kind) {
                menu.danger = None;
                menu.tab = None;
                api.send(match kind {
                    Danger::Switch => Command::SwitchAccount,
                    Danger::Delete => Command::DeleteAccount,
                });
            } else {
                menu.danger = Some((kind, now));
            }
        }
    }
}

fn tab_name(tab: Tab) -> &'static str {
    match tab {
        Tab::Profile => "Profile",
        Tab::Achievements => "Achievements",
        Tab::Milestones => "Milestones",
        Tab::Settings => "Settings",
        Tab::Player => "Player",
    }
}

fn button(
    p: &mut ChildSpawnerCommands,
    action: MenuAction,
    label: &str,
    enabled: bool,
    tint: Option<Color>,
) {
    let mut e = p.spawn((
        Tappable {
            action: Action::Menu(action),
            enabled,
        },
        match tint {
            Some(c) if enabled => theme::button_tinted(c),
            _ => theme::button(enabled),
        },
        Node {
            padding: UiRect::axes(Val::Px(18.0), Val::Px(10.0)),
            justify_content: JustifyContent::Center,
            ..default()
        },
    ));
    e.with_child((
        Text::new(label),
        TextFont::from_font_size(14.0),
        TextColor(INK),
    ));
}

fn heading(p: &mut ChildSpawnerCommands, text: &str) {
    p.spawn((
        Text::new(text),
        TextFont::from_font_size(16.0),
        TextColor(GOLD),
    ));
}

fn line(p: &mut ChildSpawnerCommands, text: impl Into<String>, size: f32, colour: Color) {
    p.spawn((
        Text::new(text.into()),
        TextFont::from_font_size(size),
        TextColor(colour),
    ));
}

fn stat_grid(p: &mut ChildSpawnerCommands, s: &tol_protocol::profile::ProfileStats) {
    p.spawn(Node {
        flex_wrap: FlexWrap::Wrap,
        column_gap: Val::Px(8.0),
        row_gap: Val::Px(8.0),
        ..default()
    })
    .with_children(|grid| {
        for (label, value) in [
            ("Land", s.tiles),
            ("Buildings", s.buildings_built),
            ("Loads", s.harvests),
            ("Troops", s.troops_trained),
            ("Victories", s.battles_won),
            ("Town hall", s.settlement_level),
        ] {
            grid.spawn((
                Node {
                    width: Val::Px(92.0),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    padding: UiRect::all(Val::Px(6.0)),
                    ..default()
                },
                BackgroundColor(CARD),
            ))
            .with_children(|c| {
                line(c, value.to_string(), 20.0, GOLD);
                line(c, label, 11.0, DIM);
            });
        }
    });
}

fn avatar_icon(icons: &Icons, avatar: i16, px: f32) -> impl Bundle {
    let (sheet, name) = AVATARS[usize::try_from(avatar).unwrap_or(0) % AVATARS.len()];
    icons.node_sized(sheet, name, px)
}

fn profile_tab(
    p: &mut ChildSpawnerCommands,
    session: &Session,
    icons: &Icons,
    menu: &mut Menu,
    commands_bio: &mut Option<Entity>,
) {
    let s = &session.state;
    let Some(me) = &s.profile else {
        line(p, "Loading your profile...", 14.0, DIM);
        return;
    };
    p.spawn(Node {
        column_gap: Val::Px(14.0),
        align_items: AlignItems::Center,
        ..default()
    })
    .with_children(|top| {
        top.spawn((
            Node {
                padding: UiRect::all(Val::Px(10.0)),
                ..default()
            },
            BackgroundColor(CARD),
        ))
        .with_child(avatar_icon(icons, me.avatar, 56.0));
        top.spawn(Node {
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(2.0),
            ..default()
        })
        .with_children(|c| {
            line(
                c,
                if me.name_set {
                    me.display_name.clone()
                } else {
                    "No name yet".to_owned()
                },
                24.0,
                INK,
            );
            if let Some(t) = &me.title {
                line(c, t.clone(), 14.0, GOLD);
            }
            line(
                c,
                format!("Joined {}", me.joined.format("%d %b %Y")),
                12.0,
                DIM,
            );
        });
        button(
            top,
            MenuAction::ChangeName,
            if me.name_set {
                "Change name"
            } else {
                "Choose a name"
            },
            true,
            None,
        );
    });
    heading(p, "Avatar");
    p.spawn(Node {
        flex_wrap: FlexWrap::Wrap,
        column_gap: Val::Px(6.0),
        row_gap: Val::Px(6.0),
        ..default()
    })
    .with_children(|grid| {
        for i in 0..AVATARS.len() {
            let chosen = usize::try_from(me.avatar).is_ok_and(|a| a == i);
            grid.spawn((
                Tappable {
                    action: Action::Menu(MenuAction::Avatar(i as i16)),
                    enabled: true,
                },
                if chosen {
                    theme::button_tinted(Color::srgb(1.0, 0.85, 0.4))
                } else {
                    theme::button(true)
                },
                Node {
                    padding: UiRect::all(Val::Px(8.0)),
                    ..default()
                },
            ))
            .with_child(avatar_icon(icons, i as i16, 32.0));
        }
    });
    heading(p, "Title");
    p.spawn(Node {
        flex_wrap: FlexWrap::Wrap,
        column_gap: Val::Px(6.0),
        row_gap: Val::Px(6.0),
        ..default()
    })
    .with_children(|row| {
        button(
            row,
            MenuAction::Title(None),
            "None",
            me.title.is_some(),
            None,
        );
        for (i, t) in me.titles.iter().enumerate() {
            let worn = me.title.as_deref() == Some(t.as_str());
            button(
                row,
                MenuAction::Title(Some(i)),
                t,
                !worn,
                worn.then_some(Color::srgb(1.0, 0.85, 0.4)),
            );
        }
        if me.titles.is_empty() {
            line(row, "Earn titles from achievements.", 12.0, DIM);
        }
    });
    heading(p, "About you");
    let field = spawn_field(
        p,
        "Say something about yourself",
        80,
        Charset::Text,
        &me.bio,
    );
    *commands_bio = Some(field);
    menu.bio = Some(field);
    p.spawn(Node {
        column_gap: Val::Px(8.0),
        ..default()
    })
    .with_children(|row| {
        button(row, MenuAction::SaveBio, "Save", true, None);
        button(row, MenuAction::Share, "Share profile", true, None);
    });
    heading(p, "Standing");
    let ranks: Vec<String> = ["Territory", "Economy", "Combat"]
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let rank = s
                .social
                .boards
                .get(i)
                .and_then(|b| b.me.as_ref())
                .map_or("-".to_owned(), |e| format!("#{}", e.rank));
            format!("{name} {rank}")
        })
        .collect();
    line(p, ranks.join("   "), 14.0, INK);
    heading(p, "Your realm");
    stat_grid(p, &me.stats);
}

fn player_tab(p: &mut ChildSpawnerCommands, session: &Session, icons: &Icons, menu: &Menu) {
    let Some(pl) = session
        .state
        .public
        .as_ref()
        .filter(|pl| Some(pl.player_id) == menu.viewing)
    else {
        line(p, "Loading...", 14.0, DIM);
        return;
    };
    p.spawn(Node {
        column_gap: Val::Px(14.0),
        align_items: AlignItems::Center,
        ..default()
    })
    .with_children(|top| {
        top.spawn((
            Node {
                padding: UiRect::all(Val::Px(10.0)),
                ..default()
            },
            BackgroundColor(CARD),
        ))
        .with_child(avatar_icon(icons, pl.avatar, 56.0));
        top.spawn(Node {
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(2.0),
            ..default()
        })
        .with_children(|c| {
            line(c, pl.display_name.clone(), 24.0, INK);
            if let Some(t) = &pl.title {
                line(c, t.clone(), 14.0, GOLD);
            }
            line(
                c,
                format!("Joined {}", pl.joined.format("%d %b %Y")),
                12.0,
                DIM,
            );
        });
    });
    if !pl.bio.is_empty() {
        line(p, pl.bio.clone(), 14.0, INK);
    }
    if !pl.featured.is_empty() {
        heading(p, "Known for");
        line(p, pl.featured.join("  -  "), 14.0, INK);
    }
    heading(p, "Their realm");
    stat_grid(p, &pl.stats);
}

fn achievements_tab(p: &mut ChildSpawnerCommands, session: &Session, category: &str) {
    let list = &session.state.achievements;
    if list.is_empty() {
        line(p, "Loading...", 14.0, DIM);
        return;
    }
    for (i, a) in list
        .iter()
        .enumerate()
        .filter(|(_, a)| a.category == category)
    {
        let next = a.tiers.iter().find(|t| !t.claimed);
        let claimable = next.is_some_and(|t| a.progress >= t.threshold);
        let done = next.is_none();
        p.spawn((
            Node {
                column_gap: Val::Px(10.0),
                padding: UiRect::all(Val::Px(10.0)),
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(if claimable {
                Color::srgba(0.93, 0.74, 0.30, 0.18)
            } else {
                CARD
            }),
        ))
        .with_children(|row| {
            row.spawn(Node {
                flex_direction: FlexDirection::Column,
                flex_grow: 1.0,
                flex_basis: Val::Px(0.0),
                row_gap: Val::Px(3.0),
                ..default()
            })
            .with_children(|c| {
                c.spawn(Node {
                    column_gap: Val::Px(8.0),
                    align_items: AlignItems::Center,
                    ..default()
                })
                .with_children(|head| {
                    line(head, a.name.clone(), 16.0, if done { GOOD } else { INK });
                    for t in &a.tiers {
                        head.spawn((
                            Node {
                                width: Val::Px(9.0),
                                height: Val::Px(9.0),
                                ..default()
                            },
                            BackgroundColor(if t.claimed {
                                GOLD
                            } else {
                                Color::srgba(0.0, 0.0, 0.0, 0.5)
                            }),
                        ));
                    }
                });
                line(c, a.description.clone(), 12.0, DIM);
                if let Some(t) = next {
                    let shown = a.progress.min(t.threshold);
                    c.spawn((
                        Node {
                            width: Val::Percent(100.0),
                            height: Val::Px(6.0),
                            ..default()
                        },
                        BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
                    ))
                    .with_child((
                        Node {
                            width: Val::Percent(
                                (shown as f32 / t.threshold.max(1) as f32 * 100.0)
                                    .clamp(2.0, 100.0),
                            ),
                            height: Val::Percent(100.0),
                            ..default()
                        },
                        BackgroundColor(if claimable { GOOD } else { GOLD }),
                    ));
                    let reward = [
                        ("f", t.reward.food),
                        ("w", t.reward.wood),
                        ("s", t.reward.stone),
                        ("g", t.reward.gold),
                    ]
                    .iter()
                    .filter(|(_, v)| *v > 0)
                    .map(|(n, v)| format!("{v}{n}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                    line(
                        c,
                        format!(
                            "{shown} / {}   reward {reward}{}",
                            t.threshold,
                            t.title
                                .as_ref()
                                .map_or(String::new(), |x| format!("   title: {x}"))
                        ),
                        12.0,
                        DIM,
                    );
                } else {
                    line(c, "Complete", 12.0, GOOD);
                }
            });
            if claimable {
                button(
                    row,
                    MenuAction::Claim(i),
                    "Claim",
                    true,
                    Some(Color::srgb(0.75, 1.0, 0.6)),
                );
            }
        });
    }
}

fn settings_tab(p: &mut ChildSpawnerCommands, session: &Session, settings: &Settings, menu: &Menu) {
    let s = &session.state;
    heading(p, "Interface");
    line(p, "Size", 13.0, DIM);
    p.spawn(Node {
        column_gap: Val::Px(8.0),
        ..default()
    })
    .with_children(|row| {
        for (size, label) in [
            (UiSize::Small, "Small"),
            (UiSize::Auto, "Auto"),
            (UiSize::Large, "Large"),
        ] {
            button(
                row,
                MenuAction::Size(size),
                label,
                true,
                (settings.ui_size == size).then_some(Color::srgb(1.0, 0.85, 0.4)),
            );
        }
    });
    p.spawn(Node {
        column_gap: Val::Px(8.0),
        flex_wrap: FlexWrap::Wrap,
        row_gap: Val::Px(8.0),
        ..default()
    })
    .with_children(|row| {
        button(
            row,
            MenuAction::ToggleMinimap,
            &format!(
                "Minimap starts open: {}",
                if settings.minimap_open { "On" } else { "Off" }
            ),
            true,
            None,
        );
        button(
            row,
            MenuAction::ToggleTapAgain,
            &format!(
                "Tap again to place: {}",
                if settings.tap_again_to_place {
                    "On"
                } else {
                    "Off"
                }
            ),
            true,
            None,
        );
    });
    heading(p, "Walkthrough");
    p.spawn(Node::default()).with_children(|row| {
        button(
            row,
            MenuAction::ReplayTutorial,
            "Replay the walkthrough",
            true,
            None,
        )
    });
    heading(p, "Account");
    let name = s
        .profile
        .as_ref()
        .map_or("-".to_owned(), |p| p.display_name.clone());
    line(
        p,
        format!("Signed in as {name} (guest account on this device)"),
        13.0,
        INK,
    );
    if !s.google_enabled {
        line(
            p,
            "Google sign-in is not set up on this server yet.",
            12.0,
            DIM,
        );
    } else if s.profile.as_ref().is_some_and(|p| p.google_linked) {
        line(
            p,
            "Google Play Games: linked. Sign in with it on a new phone to get this account back.",
            12.0,
            GOOD,
        );
    } else {
        line(
            p,
            "Link Google Play Games to keep this account safe and use it on another phone.",
            12.0,
            DIM,
        );
        p.spawn(Node::default()).with_children(|row| {
            button(
                row,
                MenuAction::LinkGoogle,
                "Link Google Play Games",
                true,
                None,
            )
        });
    }
    p.spawn(Node {
        column_gap: Val::Px(8.0),
        flex_wrap: FlexWrap::Wrap,
        row_gap: Val::Px(8.0),
        ..default()
    })
    .with_children(|row| {
        for (kind, label, sure) in [
            (
                Danger::Switch,
                "Start a new guest account",
                "Tap again: this device forgets this account",
            ),
            (
                Danger::Delete,
                "Delete my account",
                "Tap again to delete it for good",
            ),
        ] {
            let armed = menu.danger.is_some_and(|(k, _)| k == kind);
            button(
                row,
                MenuAction::Danger(kind),
                if armed { sure } else { label },
                true,
                armed.then_some(Color::srgb(1.0, 0.55, 0.45)),
            );
        }
    });
    heading(p, "About");
    line(
        p,
        format!(
            "The Open Lands {}  -  your account lives on the server, not on this phone.",
            env!("CARGO_PKG_VERSION")
        ),
        12.0,
        DIM,
    );
}

/// Rebuild the card whenever what it shows changed.
#[allow(clippy::too_many_arguments)]
fn rebuild(
    mut commands: Commands,
    session: Res<Session>,
    settings: Res<Settings>,
    icons: Res<Icons>,
    mut menu: ResMut<Menu>,
    roots: Query<Entity, With<MenuRoot>>,
    mut last: Local<Option<(Option<u8>, String)>>,
) {
    let tab_code = menu.tab.map(|t| t as u8);
    // not the data revision: it changes every few seconds, and a rebuild would lose typed text and the scroll
    let s = &session.state;
    let mine = s.profile.as_ref().map_or(String::new(), |p| {
        format!(
            "{}|{}|{:?}|{}|{}|{:?}|{}",
            p.display_name,
            p.avatar,
            p.title,
            p.bio,
            p.claimable,
            p.stats,
            p.titles.len()
        )
    });
    let achievements: String = s
        .achievements
        .iter()
        .map(|a| {
            format!(
                "{}:{}:{};",
                a.id,
                a.progress,
                a.tiers.iter().filter(|t| t.claimed).count()
            )
        })
        .collect();
    let key = (
        tab_code,
        format!(
            "{mine}#{achievements}#{:?}#{:?}#{:?}#{}",
            *settings,
            menu.danger.map(|(d, _)| d as u8),
            s.public.as_ref().map(|p| p.player_id),
            s.google_enabled
        ),
    );
    if last.as_ref() == Some(&key) && !roots.is_empty() == menu.tab.is_some() {
        return;
    }
    *last = Some(key);
    for e in &roots {
        commands.entity(e).despawn();
    }
    let Some(tab) = menu.tab else {
        return;
    };
    let mut bio = None;
    let mut menu_ref = std::mem::take(&mut *menu);
    commands
        .spawn((
            MenuRoot,
            HudRect,
            Tappable {
                action: Action::Noop,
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
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.6)),
        ))
        .with_children(|root| {
            root.spawn((
                theme::panel(),
                Tappable {
                    action: Action::Noop,
                    enabled: true,
                },
                Node {
                    width: Val::Px(780.0),
                    max_width: Val::Percent(94.0),
                    height: Val::Percent(90.0),
                    padding: UiRect::axes(Val::Px(26.0), Val::Px(24.0)),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(10.0),
                    ..default()
                },
            ))
            .with_children(|card| {
                // tabs and Close
                card.spawn(Node {
                    column_gap: Val::Px(6.0),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    ..default()
                })
                .with_children(|bar| {
                    bar.spawn(Node {
                        column_gap: Val::Px(6.0),
                        flex_wrap: FlexWrap::Wrap,
                        ..default()
                    })
                    .with_children(|tabs| {
                        for t in [
                            Tab::Profile,
                            Tab::Achievements,
                            Tab::Milestones,
                            Tab::Settings,
                        ] {
                            button(
                                tabs,
                                MenuAction::Open(t),
                                tab_name(t),
                                true,
                                (t == tab).then_some(Color::srgb(1.0, 0.85, 0.4)),
                            );
                        }
                        if tab == Tab::Player {
                            button(
                                tabs,
                                MenuAction::Open(Tab::Player),
                                "Player",
                                true,
                                Some(Color::srgb(1.0, 0.85, 0.4)),
                            );
                        }
                    });
                    button(bar, MenuAction::Close, "Close", true, None);
                });
                card.spawn((
                    Scrollable,
                    ScrollPosition::default(),
                    Node {
                        flex_direction: FlexDirection::Column,
                        flex_grow: 1.0,
                        flex_basis: Val::Px(0.0),
                        row_gap: Val::Px(10.0),
                        overflow: Overflow::scroll_y(),
                        ..default()
                    },
                ))
                .with_children(|body| match tab {
                    Tab::Profile => profile_tab(body, &session, &icons, &mut menu_ref, &mut bio),
                    Tab::Player => player_tab(body, &session, &icons, &menu_ref),
                    Tab::Achievements => achievements_tab(body, &session, "achievement"),
                    Tab::Milestones => achievements_tab(body, &session, "milestone"),
                    Tab::Settings => settings_tab(body, &session, &settings, &menu_ref),
                });
            });
        });
    *menu = menu_ref;
}
