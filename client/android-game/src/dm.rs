//! Direct messages in the chat card: the list of conversations, one conversation (with quick lines and a text
//! field), and the request / accept / block controls. A first message is a request the other side has to answer
//! (the server enforces it); this module only shows the state and sends what the player taps.

use bevy::prelude::*;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::{
    api::{Api, Command, Session},
    sidebar::{CARD, GOLD, Sidebar, time_ago},
    textinput::{Charset, Edited, TextField, spawn_field},
    ui::{Action, DIM, INK, Tappable, text_line},
};

/// What a tap in the direct-message view asks for.
#[derive(Clone, Copy, PartialEq)]
pub enum DmClick {
    Open(Uuid),
    Back,
    Say(&'static str),
    Send,
    Accept,
    Block,
    Unblock,
}

const LINES: [&str; 4] = ["Hello!", "Peace?", "Let's ally", "Good luck"];

fn small_button(p: &mut ChildSpawnerCommands, click: DmClick, label: &str, tint: Option<Color>) {
    p.spawn((
        Tappable {
            action: Action::Dm(click),
            enabled: true,
        },
        Node {
            padding: UiRect::axes(Val::Px(14.0), Val::Px(8.0)),
            min_height: Val::Px(40.0),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            ..default()
        },
        tint.map_or_else(|| crate::theme::button(true), crate::theme::button_tinted),
    ))
    .with_child((
        Text::new(label.to_owned()),
        TextFont::from_font_size(14.0),
        TextColor(INK),
    ));
}

/// The direct-message view. Returns the text field, if one was made (so its text can be kept between rebuilds).
pub fn view(
    p: &mut ChildSpawnerCommands,
    side: &Sidebar,
    session: &Session,
    draft: &str,
    now: DateTime<Utc>,
) -> Option<Entity> {
    let s = &session.state;
    let Some(with) = side.dm else {
        // the conversations
        if s.social.dm_threads.is_empty() {
            p.spawn((
                Node {
                    padding: UiRect::all(Val::Px(14.0)),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(4.0),
                    ..default()
                },
                BackgroundColor(CARD),
            ))
            .with_children(|c| {
                text_line(c, "No conversations yet", 16.0, INK);
                text_line(
                    c,
                    "Tap another player's town hall on the map and choose Chat.",
                    13.0,
                    DIM,
                );
            });
        }
        for t in &s.social.dm_threads {
            let note = match (t.status.as_str(), t.started_by_me) {
                ("blocked", _) => "blocked".to_owned(),
                ("pending", false) => "wants to chat".to_owned(),
                ("pending", true) => "waiting for an answer".to_owned(),
                _ => t.last_body.clone().unwrap_or_default(),
            };
            p.spawn((
                Tappable {
                    action: Action::Dm(DmClick::Open(t.player_id)),
                    enabled: true,
                },
                Node {
                    padding: UiRect::axes(Val::Px(12.0), Val::Px(8.0)),
                    min_height: Val::Px(48.0),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(8.0),
                    ..default()
                },
                crate::theme::button(true),
            ))
            .with_children(|row| {
                row.spawn(Node {
                    flex_direction: FlexDirection::Column,
                    flex_shrink: 1.0,
                    min_width: Val::Px(0.0),
                    ..default()
                })
                .with_children(|c| {
                    text_line(c, t.name.clone(), 15.0, INK);
                    text_line(c, note, 12.0, DIM);
                });
                if t.unread > 0 {
                    row.spawn((
                        Node {
                            min_width: Val::Px(22.0),
                            height: Val::Px(22.0),
                            padding: UiRect::horizontal(Val::Px(6.0)),
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            border_radius: BorderRadius::all(Val::Px(11.0)),
                            ..default()
                        },
                        BackgroundColor(Color::srgb(0.82, 0.22, 0.18)),
                    ))
                    .with_child((
                        Text::new(t.unread.to_string()),
                        TextFont::from_font_size(12.0),
                        TextColor(Color::WHITE),
                    ));
                }
            });
        }
        return None;
    };

    let thread = s.social.dm_threads.iter().find(|t| t.player_id == with);
    let name = thread
        .map(|t| t.name.clone())
        .or_else(|| {
            s.vision
                .as_ref()
                .and_then(|v| v.players.iter().find(|p| p.player_id == with))
                .map(|p| p.name.clone())
        })
        .unwrap_or_else(|| "Player".to_owned());
    p.spawn(Node {
        justify_content: JustifyContent::SpaceBetween,
        align_items: AlignItems::Center,
        column_gap: Val::Px(8.0),
        ..default()
    })
    .with_children(|bar| {
        small_button(bar, DmClick::Back, "Back", None);
        bar.spawn((
            Text::new(name),
            TextFont::from_font_size(17.0),
            TextColor(GOLD),
        ));
        if thread.is_some_and(|t| t.blocked_by_me) {
            small_button(bar, DmClick::Unblock, "Unblock", None);
        } else {
            small_button(bar, DmClick::Block, "Block", None);
        }
    });
    let pending_for_me = thread.is_some_and(|t| t.status == "pending" && !t.started_by_me);
    let waiting = thread.is_some_and(|t| t.status == "pending" && t.started_by_me);
    let blocked = thread.is_some_and(|t| t.status == "blocked");
    if pending_for_me {
        p.spawn((
            Node {
                padding: UiRect::all(Val::Px(12.0)),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(8.0),
                ..default()
            },
            BackgroundColor(CARD),
        ))
        .with_children(|c| {
            text_line(
                c,
                "wants to chat with you. Answer, or block them.",
                14.0,
                INK,
            );
            c.spawn(Node {
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|row| {
                small_button(
                    row,
                    DmClick::Accept,
                    "Accept",
                    Some(Color::srgb(0.45, 0.8, 0.45)),
                );
                small_button(row, DmClick::Block, "Block", None);
            });
        });
    }
    p.spawn(Node {
        flex_direction: FlexDirection::Column,
        row_gap: Val::Px(5.0),
        ..default()
    })
    .with_children(|list| {
        if s.social.dm_messages.is_empty() {
            text_line(list, "No messages yet.", 13.0, DIM);
        }
        for m in s.social.dm_messages.iter().rev().take(8).rev() {
            let own = Some(m.sender_player_id) == s.player_id;
            list.spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
                    align_self: if own {
                        AlignSelf::FlexEnd
                    } else {
                        AlignSelf::FlexStart
                    },
                    max_width: Val::Percent(86.0),
                    ..default()
                },
                BackgroundColor(if own {
                    Color::srgba(0.93, 0.74, 0.30, 0.20)
                } else {
                    CARD
                }),
            ))
            .with_children(|bubble| {
                text_line(bubble, m.body.clone(), 14.0, INK);
                text_line(bubble, time_ago(now, m.created_at), 11.0, DIM);
            });
        }
    });
    if blocked {
        text_line(p, "This conversation is blocked.", 13.0, DIM);
        return None;
    }
    if waiting {
        text_line(
            p,
            "Your message is a request. You can write again once they answer.",
            13.0,
            DIM,
        );
        return None;
    }
    p.spawn(Node {
        flex_wrap: FlexWrap::Wrap,
        column_gap: Val::Px(6.0),
        row_gap: Val::Px(6.0),
        ..default()
    })
    .with_children(|row| {
        for line in LINES {
            small_button(row, DmClick::Say(line), line, None);
        }
    });
    let mut field = None;
    p.spawn(Node {
        column_gap: Val::Px(8.0),
        align_items: AlignItems::Center,
        ..default()
    })
    .with_children(|row| {
        field = Some(spawn_field(
            row,
            "Write a message",
            200,
            Charset::Text,
            draft,
        ));
        small_button(
            row,
            DmClick::Send,
            "Send",
            Some(Color::srgb(1.0, 0.85, 0.4)),
        );
    });
    field
}

/// Act on a tap in the direct-message view.
pub fn act(
    api: Res<Api>,
    mut side: ResMut<Sidebar>,
    mut fields: Query<(&mut TextField, &mut Edited)>,
) {
    let Some(click) = side.dm_click.take() else {
        return;
    };
    let with = side.dm;
    match click {
        DmClick::Open(id) => {
            side.dm = Some(id);
            api.send(Command::DmWith(Some(id)));
        }
        DmClick::Back => {
            side.dm = None;
            api.send(Command::DmWith(None));
        }
        DmClick::Say(text) => {
            if let Some(to) = with {
                api.send(Command::DmSay {
                    to,
                    body: text.to_owned(),
                });
            }
        }
        DmClick::Send => {
            if let (Some(to), Some(entity)) = (with, side.dm_field)
                && let Ok((mut field, mut edited)) = fields.get_mut(entity)
            {
                let body = field.value.trim().to_owned();
                if !body.is_empty() {
                    api.send(Command::DmSay { to, body });
                    field.value.clear();
                    edited.0 = true;
                }
            }
        }
        DmClick::Accept => {
            if let Some(to) = with {
                api.send(Command::DmAccept(to));
            }
        }
        DmClick::Block => {
            if let Some(to) = with {
                api.send(Command::DmBlock(to));
            }
        }
        DmClick::Unblock => {
            if let Some(to) = with {
                api.send(Command::DmUnblock(to));
            }
        }
    }
}
