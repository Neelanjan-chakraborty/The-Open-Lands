//! The left side: a slim rail of three icon buttons (chat, feed, standings) and the drawer each one opens. The
//! drawer is a small card beside the rail, so the map stays in view and draggable around it.
//!
//! * Chat: global and team (kingdom) channels, quick lines to say.
//! * Feed: your notices (builds finished, level ups, orders) and the world's chronicle, with an unread badge.
//! * Standings: where you rank on the territory, economy and combat boards, and the global top ten.

use std::collections::VecDeque;

use bevy::prelude::*;
use chrono::{DateTime, Utc};
use tol_protocol::{ChatMessageDto, LeaderboardEntryDto};
use uuid::Uuid;

use crate::{
    api::Session,
    hud::{HudRect, Icons},
    ui::{Action, BAR_H, DIM, INK, Tappable, kind_name, text_line},
};

const RAIL_W: f32 = 56.0;
pub(crate) const GOLD: Color = Color::srgb(0.93, 0.74, 0.30);
pub(crate) const CARD: Color = Color::srgba(1.0, 1.0, 1.0, 0.06);
const MINE: Color = Color::srgba(0.93, 0.74, 0.30, 0.20);
const MAX_NOTICES: usize = 30;

pub const CHAT_LINES: [&str; 6] = [
    "Hello!",
    "Peace?",
    "Good luck",
    "Need allies",
    "Well played",
    "Thanks!",
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Chat,
    Feed,
    Stats,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum ChatTab {
    #[default]
    Global,
    Team,
    Direct,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum BoardTab {
    #[default]
    Territory,
    Economy,
    Combat,
}

impl BoardTab {
    const fn index(self) -> usize {
        match self {
            Self::Territory => 0,
            Self::Economy => 1,
            Self::Combat => 2,
        }
    }

    const fn title(self) -> &'static str {
        match self {
            Self::Territory => "Territory",
            Self::Economy => "Economy",
            Self::Combat => "Combat",
        }
    }

    const fn icon(self) -> (&'static str, &'static str) {
        match self {
            Self::Territory => ("ui", "territory_claim"),
            Self::Economy => ("economy", "trade"),
            Self::Combat => ("military", "attack"),
        }
    }
}

/// Which drawer is open, and the sub-tab of the chat and standings drawers.
#[derive(Resource, Default)]
pub struct Sidebar {
    pub open: Option<Tab>,
    pub chat: ChatTab,
    pub board: BoardTab,
    /// The direct-message conversation that is open, a tap waiting to be handled, and the text field of its draft.
    pub dm: Option<uuid::Uuid>,
    pub dm_click: Option<crate::dm::DmClick>,
    pub dm_field: Option<Entity>,
}

/// What happened to me lately, collected on this device from the session's changes.
#[derive(Resource, Default)]
struct Notices {
    items: VecDeque<(DateTime<Utc>, String)>,
    /// How many notices ever, and how many were counted when the feed was last opened.
    total: usize,
    seen_total: usize,
    /// The newest chronicle entry id at the time the feed was last opened.
    seen_feed: i64,
}

#[derive(Component)]
struct DrawerRoot;
#[derive(Component)]
struct FeedBadge;
#[derive(Component)]
struct FeedBadgeText;

pub struct SidebarPlugin;

impl Plugin for SidebarPlugin {
    fn build(&self, app: &mut App) {
        let open = std::env::var("TOL_SIDEBAR")
            .ok()
            .and_then(|v| match v.as_str() {
                "chat" => Some(Tab::Chat),
                "feed" => Some(Tab::Feed),
                "stats" => Some(Tab::Stats),
                _ => None,
            });
        let open = open.or_else(|| std::env::var_os("TOL_WORLD").map(|_| Tab::Stats));
        let team = std::env::var_os("TOL_TEAM").is_some();
        app.insert_resource(Sidebar {
            open,
            chat: if team { ChatTab::Team } else { ChatTab::Global },
            board: BoardTab::Territory,
            dm: None,
            dm_click: None,
            dm_field: None,
        })
        .init_resource::<Notices>()
        .add_systems(Startup, spawn_rail.after(crate::hud::load_icons))
        .add_systems(
            Update,
            (
                crate::dm::act,
                collect_notices,
                mark_seen,
                update_badge,
                rebuild_drawer,
            )
                .chain(),
        );
    }
}

fn spawn_rail(mut commands: Commands, icons: Res<Icons>) {
    commands
        .spawn((
            HudRect,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(BAR_H + 8.0),
                left: Val::Px(8.0),
                width: Val::Px(RAIL_W),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(8.0),
                padding: UiRect::all(Val::Px(4.0)),
                ..default()
            },
            crate::theme::panel(),
        ))
        .with_children(|rail| {
            // the profile and menu button
            rail.spawn((
                Tappable {
                    action: Action::Menu(crate::menu::MenuAction::Open(crate::menu::Tab::Profile)),
                    enabled: true,
                },
                Node {
                    width: Val::Px(RAIL_W - 8.0),
                    height: Val::Px(RAIL_W - 8.0),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    ..default()
                },
                crate::theme::button(true),
            ))
            .with_child(icons.node("ui", "profile"));
            for (tab, sheet, icon) in [
                (Tab::Chat, "ui", "chat"),
                (Tab::Feed, "ui", "notifications"),
                (Tab::Stats, "ui", "leaderboard"),
            ] {
                rail.spawn((
                    Tappable {
                        action: Action::Sidebar(tab),
                        enabled: true,
                    },
                    Node {
                        width: Val::Px(RAIL_W - 8.0),
                        height: Val::Px(RAIL_W - 8.0),
                        justify_content: JustifyContent::Center,
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    crate::theme::button(true),
                ))
                .with_children(|b| {
                    b.spawn(icons.node(sheet, icon));
                    if tab == Tab::Feed {
                        b.spawn((
                            FeedBadge,
                            Node {
                                position_type: PositionType::Absolute,
                                top: Val::Px(-4.0),
                                right: Val::Px(-4.0),
                                min_width: Val::Px(18.0),
                                height: Val::Px(18.0),
                                justify_content: JustifyContent::Center,
                                align_items: AlignItems::Center,
                                display: Display::None,
                                ..default()
                            },
                            BackgroundColor(Color::srgb(0.82, 0.22, 0.18)),
                        ))
                        .with_child((
                            FeedBadgeText,
                            Text::new("0"),
                            TextFont::from_font_size(11.0),
                            TextColor(Color::WHITE),
                        ));
                    }
                });
            }
        });
}

fn mine(entry: &tol_protocol::world_state::ChronicleEntryDto, me: Option<Uuid>) -> bool {
    me.is_some()
        && (entry.actor_player_id == me || entry.from_player_id == me || entry.to_player_id == me)
}

/// What `collect_notices` saw last time: revision, toast, settlement level, queued items.
type NoticeMemory = (u64, Option<String>, i32, Vec<(uuid::Uuid, Option<String>)>);

/// Turn the session's changes into notices: a finished build, a level up, the toast of each order.
fn collect_notices(
    session: Res<Session>,
    mut notices: ResMut<Notices>,
    mut last: Local<NoticeMemory>,
) {
    let s = &session.state;
    let Some(e) = &s.economy else {
        return;
    };
    let now = s.server_now();
    let mut push = |text: String| {
        notices.items.push_front((now, text));
        notices.items.truncate(MAX_NOTICES);
        notices.total += 1;
    };
    let first = last.0 == 0;
    // the toast of each order
    if s.message != last.1 {
        if let Some(message) = &s.message
            && !first
        {
            push(message.clone());
        }
        last.1 = s.message.clone();
    }
    // a level up
    if !first && e.settlement_level > last.2 {
        push(format!("Town Hall reached level {}", e.settlement_level));
    }
    // a build or upgrade that left the queue
    let queue: Vec<(uuid::Uuid, Option<String>)> = e
        .queue
        .iter()
        .map(|i| {
            (
                i.id.as_uuid(),
                i.building_kind.map(|k| kind_name(k).to_owned()),
            )
        })
        .collect();
    if !first {
        for (id, name) in &last.3 {
            if !queue.iter().any(|(q, _)| q == id) {
                push(format!(
                    "{} is ready",
                    name.clone().unwrap_or_else(|| "Town Hall upgrade".into())
                ));
            }
        }
    }
    last.0 = s.revision.max(1);
    last.2 = e.settlement_level;
    last.3 = queue;
}

/// While the feed is open everything in it counts as read.
fn mark_seen(side: Res<Sidebar>, session: Res<Session>, mut notices: ResMut<Notices>) {
    if side.open == Some(Tab::Feed) {
        notices.seen_total = notices.total;
        notices.seen_feed = session
            .state
            .social
            .feed
            .iter()
            .map(|f| f.id)
            .max()
            .unwrap_or(0);
    }
}

fn unread(session: &Session, notices: &Notices) -> usize {
    let me = session.state.player_id;
    let chronicle = session
        .state
        .social
        .feed
        .iter()
        .filter(|f| f.id > notices.seen_feed && mine(f, me))
        .count();
    notices.total - notices.seen_total.min(notices.total) + chronicle
}

fn update_badge(
    session: Res<Session>,
    notices: Res<Notices>,
    mut badge: Query<&mut Node, With<FeedBadge>>,
    mut text: Query<&mut Text, With<FeedBadgeText>>,
) {
    let count = unread(&session, &notices);
    if let Ok(mut node) = badge.single_mut() {
        node.display = if count > 0 {
            Display::Flex
        } else {
            Display::None
        };
    }
    if let Ok(mut t) = text.single_mut() {
        t.0 = if count > 9 {
            "9+".to_owned()
        } else {
            count.to_string()
        };
    }
}

pub(crate) fn time_ago(now: DateTime<Utc>, at: DateTime<Utc>) -> String {
    let secs = (now - at).num_seconds().max(0);
    match secs {
        0..=59 => "now".to_owned(),
        60..=3599 => format!("{}m", secs / 60),
        3600..=86399 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86400),
    }
}

/// A stable colour for a player's name.
fn name_colour(id: Uuid) -> Color {
    const PALETTE: [(f32, f32, f32); 6] = [
        (0.55, 0.78, 0.95),
        (0.95, 0.65, 0.45),
        (0.62, 0.88, 0.55),
        (0.88, 0.60, 0.90),
        (0.95, 0.85, 0.45),
        (0.55, 0.88, 0.82),
    ];
    let (r, g, b) = PALETTE[usize::from(id.as_bytes()[15]) % PALETTE.len()];
    Color::srgb(r, g, b)
}

fn sender(m: &ChatMessageDto) -> String {
    m.sender_name
        .clone()
        .unwrap_or_else(|| format!("Player {}", &m.sender_player_id.to_string()[..4]))
}

fn pill(p: &mut ChildSpawnerCommands, action: Action, label: &str, active: bool) {
    p.spawn((
        Tappable {
            action,
            enabled: true,
        },
        Node {
            padding: UiRect::axes(Val::Px(14.0), Val::Px(6.0)),
            ..default()
        },
        if active {
            crate::theme::button_tinted(Color::srgb(1.0, 0.82, 0.45))
        } else {
            crate::theme::button(true)
        },
    ))
    .with_child((
        Text::new(label),
        TextFont::from_font_size(14.0),
        TextColor(if active { Color::WHITE } else { DIM }),
    ));
}

fn header(p: &mut ChildSpawnerCommands, icons: &Icons, sheet: &str, icon: &str, title: &str) {
    p.spawn(Node {
        column_gap: Val::Px(8.0),
        align_items: AlignItems::Center,
        ..default()
    })
    .with_children(|h| {
        h.spawn(icons.node(sheet, icon));
        h.spawn((
            Text::new(title),
            TextFont::from_font_size(19.0),
            TextColor(GOLD),
        ));
    });
}

fn chat_view(
    p: &mut ChildSpawnerCommands,
    side: &Sidebar,
    session: &Session,
    icons: &Icons,
    now: DateTime<Utc>,
    draft: &str,
    dm_field: &mut Option<Entity>,
) {
    let s = &session.state;
    header(p, icons, "ui", "chat", "Chat");
    p.spawn(Node {
        column_gap: Val::Px(8.0),
        ..default()
    })
    .with_children(|row| {
        pill(
            row,
            Action::ChatTab(ChatTab::Global),
            "Global",
            side.chat == ChatTab::Global,
        );
        pill(
            row,
            Action::ChatTab(ChatTab::Team),
            "Team",
            side.chat == ChatTab::Team,
        );
        let unread: i64 = s.social.dm_threads.iter().map(|t| t.unread).sum();
        pill(
            row,
            Action::ChatTab(ChatTab::Direct),
            &if unread > 0 {
                format!("Direct ({unread})")
            } else {
                "Direct".to_owned()
            },
            side.chat == ChatTab::Direct,
        );
    });
    if side.chat == ChatTab::Direct {
        *dm_field = crate::dm::view(p, side, session, draft, now);
        return;
    }
    let messages = match side.chat {
        ChatTab::Global => Some(&s.social.chat),
        ChatTab::Team => s.social.team_chat.as_ref(),
        ChatTab::Direct => return,
    };
    let Some(messages) = messages else {
        p.spawn((
            Node {
                padding: UiRect::all(Val::Px(12.0)),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(4.0),
                ..default()
            },
            BackgroundColor(CARD),
        ))
        .with_children(|c| {
            text_line(c, "No team yet", 16.0, INK);
            text_line(
                c,
                "Team chat is your kingdom's private channel. Found or join a kingdom to use it.",
                13.0,
                DIM,
            );
        });
        return;
    };
    p.spawn(Node {
        flex_direction: FlexDirection::Column,
        row_gap: Val::Px(5.0),
        ..default()
    })
    .with_children(|list| {
        if messages.is_empty() {
            text_line(list, "Quiet so far. Say hello!", 13.0, DIM);
        }
        for m in messages.iter().rev().take(9).rev() {
            let own = Some(m.sender_player_id) == s.player_id;
            list.spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::axes(Val::Px(10.0), Val::Px(5.0)),
                    align_self: if own {
                        AlignSelf::FlexEnd
                    } else {
                        AlignSelf::FlexStart
                    },
                    max_width: Val::Percent(88.0),
                    ..default()
                },
                BackgroundColor(if own { MINE } else { CARD }),
            ))
            .with_children(|bubble| {
                bubble
                    .spawn(Node {
                        column_gap: Val::Px(8.0),
                        ..default()
                    })
                    .with_children(|meta| {
                        meta.spawn((
                            Text::new(if own { "You".to_owned() } else { sender(m) }),
                            TextFont::from_font_size(12.0),
                            TextColor(if own {
                                GOLD
                            } else {
                                name_colour(m.sender_player_id)
                            }),
                        ));
                        meta.spawn((
                            Text::new(time_ago(now, m.created_at)),
                            TextFont::from_font_size(11.0),
                            TextColor(DIM),
                        ));
                    });
                text_line(bubble, m.body.clone(), 14.0, INK);
            });
        }
    });
    p.spawn(Node {
        flex_wrap: FlexWrap::Wrap,
        column_gap: Val::Px(6.0),
        row_gap: Val::Px(6.0),
        ..default()
    })
    .with_children(|row| {
        for line in CHAT_LINES {
            row.spawn((
                Tappable {
                    action: Action::Say(line),
                    enabled: true,
                },
                Node {
                    padding: UiRect::axes(Val::Px(10.0), Val::Px(5.0)),
                    ..default()
                },
                crate::theme::button(true),
            ))
            .with_child((
                Text::new(line),
                TextFont::from_font_size(13.0),
                TextColor(INK),
            ));
        }
    });
}

fn feed_view(
    p: &mut ChildSpawnerCommands,
    session: &Session,
    notices: &Notices,
    icons: &Icons,
    now: DateTime<Utc>,
) {
    let s = &session.state;
    header(p, icons, "ui", "notifications", "Feed");
    for offer in s.social.offers.iter().filter(|o| o.status == "pending") {
        p.spawn((
            Tappable {
                action: Action::AcceptOffer(offer.id),
                enabled: true,
            },
            Node {
                flex_direction: FlexDirection::Column,
                padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
                ..default()
            },
            BackgroundColor(Color::srgb(0.40, 0.28, 0.10)),
        ))
        .with_children(|c| {
            text_line(
                c,
                format!("Alliance offer: {}h pact", offer.term_hours),
                14.0,
                GOLD,
            );
            text_line(
                c,
                format!(
                    "from {}  -  tap to accept",
                    &offer.proposer_player_id.to_string()[..8]
                ),
                12.0,
                DIM,
            );
        });
    }
    // one list, newest first: my notices and the chronicle
    let mut rows: Vec<(DateTime<Utc>, bool, String, &str)> = Vec::new();
    for (at, text) in &notices.items {
        rows.push((*at, true, text.clone(), "build"));
    }
    for f in &s.social.feed {
        let sheet = if f.kind.contains("conquest")
            || f.kind.contains("captur")
            || f.kind.contains("siege")
            || f.kind.contains("occup")
        {
            "attack"
        } else if f.kind.contains("claim") || f.kind.contains("found") {
            "territory_claim"
        } else {
            "chronicle"
        };
        rows.push((
            f.occurred_at,
            mine(f, s.player_id),
            f.narrative.clone(),
            sheet,
        ));
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.0));
    p.spawn(Node {
        flex_direction: FlexDirection::Column,
        row_gap: Val::Px(5.0),
        ..default()
    })
    .with_children(|list| {
        if rows.is_empty() {
            text_line(
                list,
                "Nothing yet. Build, claim and march to make history.",
                13.0,
                DIM,
            );
        }
        for (at, mine, text, icon) in rows.into_iter().take(10) {
            list.spawn((
                Node {
                    column_gap: Val::Px(8.0),
                    padding: UiRect::all(Val::Px(7.0)),
                    align_items: AlignItems::Center,
                    ..default()
                },
                BackgroundColor(if mine { MINE } else { CARD }),
            ))
            .with_children(|row| {
                let sheet = match icon {
                    "attack" => "military",
                    "build" => "economy",
                    _ => "ui",
                };
                row.spawn(icons.node(sheet, icon));
                row.spawn(Node {
                    flex_direction: FlexDirection::Column,
                    flex_shrink: 1.0,
                    ..default()
                })
                .with_children(|t| {
                    text_line(t, text, 13.0, INK);
                    text_line(
                        t,
                        format!(
                            "{}{}",
                            if mine { "you - " } else { "world - " },
                            time_ago(now, at)
                        ),
                        11.0,
                        DIM,
                    );
                });
            });
        }
    });
}

fn rank_colour(rank: i64) -> Color {
    match rank {
        1 => Color::srgb(0.95, 0.78, 0.25),
        2 => Color::srgb(0.78, 0.80, 0.84),
        3 => Color::srgb(0.80, 0.52, 0.30),
        _ => Color::srgb(0.38, 0.30, 0.20),
    }
}

fn stats_view(p: &mut ChildSpawnerCommands, side: &Sidebar, session: &Session, icons: &Icons) {
    let s = &session.state;
    header(p, icons, "ui", "leaderboard", "Standings");
    // my place on each board
    p.spawn(Node {
        column_gap: Val::Px(6.0),
        ..default()
    })
    .with_children(|row| {
        for tab in [BoardTab::Territory, BoardTab::Economy, BoardTab::Combat] {
            let me = s.social.boards.get(tab.index()).and_then(|b| b.me.as_ref());
            row.spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    flex_grow: 1.0,
                    padding: UiRect::all(Val::Px(6.0)),
                    row_gap: Val::Px(1.0),
                    ..default()
                },
                BackgroundColor(MINE),
            ))
            .with_children(|c| {
                let (sheet, icon) = tab.icon();
                c.spawn(icons.node(sheet, icon));
                text_line(
                    c,
                    me.map_or("-".to_owned(), |e| format!("#{}", e.rank)),
                    20.0,
                    GOLD,
                );
                text_line(
                    c,
                    me.map_or(tab.title().to_owned(), |e| format!("{} pts", e.score)),
                    11.0,
                    DIM,
                );
            });
        }
    });
    p.spawn(Node {
        column_gap: Val::Px(6.0),
        ..default()
    })
    .with_children(|row| {
        for tab in [BoardTab::Territory, BoardTab::Economy, BoardTab::Combat] {
            pill(row, Action::BoardTab(tab), tab.title(), side.board == tab);
        }
    });
    let board = s.social.boards.get(side.board.index());
    let top = board
        .and_then(|b| b.entries.first())
        .map_or(1, |e| e.score.max(1));
    p.spawn(Node {
        flex_direction: FlexDirection::Column,
        row_gap: Val::Px(4.0),
        ..default()
    })
    .with_children(|list| {
        let Some(board) = board else {
            text_line(list, "Loading the rankings...", 13.0, DIM);
            return;
        };
        let me_id = s.player_id;
        let mut shown_me = false;
        for e in &board.entries {
            let own = Some(e.player_id) == me_id;
            shown_me |= own;
            entry_row(list, e, own, top);
        }
        if let (false, Some(me)) = (shown_me, &board.me) {
            text_line(list, "...", 12.0, DIM);
            entry_row(list, me, true, top);
        }
    });
}

fn entry_row(list: &mut ChildSpawnerCommands, e: &LeaderboardEntryDto, own: bool, top: i64) {
    list.spawn((
        Tappable {
            action: Action::Menu(crate::menu::MenuAction::View(e.player_id)),
            enabled: true,
        },
        Node {
            column_gap: Val::Px(8.0),
            padding: UiRect::axes(Val::Px(6.0), Val::Px(4.0)),
            align_items: AlignItems::Center,
            ..default()
        },
        BackgroundColor(if own { MINE } else { CARD }),
    ))
    .with_children(|row| {
        row.spawn((
            Node {
                width: Val::Px(26.0),
                height: Val::Px(26.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(rank_colour(e.rank)),
        ))
        .with_child((
            Text::new(e.rank.to_string()),
            TextFont::from_font_size(14.0),
            TextColor(if e.rank <= 3 {
                Color::srgb(0.12, 0.09, 0.04)
            } else {
                INK
            }),
        ));
        row.spawn(Node {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            row_gap: Val::Px(2.0),
            ..default()
        })
        .with_children(|c| {
            c.spawn(Node {
                justify_content: JustifyContent::SpaceBetween,
                ..default()
            })
            .with_children(|line| {
                line.spawn((
                    Text::new(if own {
                        format!("{} (you)", e.name)
                    } else {
                        e.name.clone()
                    }),
                    TextFont::from_font_size(13.0),
                    TextColor(if own { GOLD } else { INK }),
                ));
                line.spawn((
                    Text::new(e.score.to_string()),
                    TextFont::from_font_size(13.0),
                    TextColor(DIM),
                ));
            });
            c.spawn((
                Node {
                    width: Val::Percent(100.0),
                    height: Val::Px(3.0),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.5)),
            ))
            .with_child((
                Node {
                    width: Val::Percent((e.score as f32 / top as f32 * 100.0).clamp(2.0, 100.0)),
                    height: Val::Percent(100.0),
                    ..default()
                },
                BackgroundColor(rank_colour(e.rank.min(4))),
            ));
        });
    });
}

/// What the drawer was last built for: tab, chat tab, board tab, data revision, notice count, feed length.
type DrawerKey = (Option<u8>, u8, u8, u64, usize, usize);

#[allow(clippy::too_many_arguments)]
fn rebuild_drawer(
    mut commands: Commands,
    mut side: ResMut<Sidebar>,
    session: Res<Session>,
    notices: Res<Notices>,
    icons: Res<Icons>,
    drawer: Query<Entity, With<DrawerRoot>>,
    fields: Query<&crate::textinput::TextField>,
    mut last: Local<Option<DrawerKey>>,
) {
    let tab_code = side.open.map(|t| t as u8);
    // while a message is being written the card is not rebuilt for every data change (the draft would flicker):
    // only when the conversation itself changed
    let writing = side.open == Some(Tab::Chat) && side.chat == ChatTab::Direct && side.dm.is_some();
    let data = if writing {
        (session.state.social.dm_messages.len() as u64) * 31
            + session.state.social.dm_threads.len() as u64
    } else {
        session.state.revision
    };
    let key = (
        tab_code,
        side.chat as u8,
        side.board as u8,
        data ^ side.dm.map_or(0, |d| d.as_u128() as u64),
        notices.total,
        session.state.social.feed.len(),
    );
    if *last == Some(key) {
        return;
    }
    *last = Some(key);
    let draft = side
        .dm_field
        .and_then(|e| fields.get(e).ok())
        .map(|f| f.value.clone())
        .unwrap_or_default();
    for e in &drawer {
        commands.entity(e).despawn();
    }
    side.dm_field = None;
    let Some(tab) = side.open else {
        return;
    };
    let now = session.state.server_now();
    let mut dm_field = None;
    let card = crate::cards::spawn_card(&mut commands, DrawerRoot, Action::DismissCard, 520.0);
    commands.entity(card).with_children(|p| match tab {
        Tab::Chat => chat_view(p, &side, &session, &icons, now, &draft, &mut dm_field),
        Tab::Feed => feed_view(p, &session, &notices, &icons, now),
        Tab::Stats => stats_view(p, &side, &session, &icons),
    });
    side.dm_field = dm_field;
}
