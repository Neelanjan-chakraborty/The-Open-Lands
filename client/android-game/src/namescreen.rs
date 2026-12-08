//! The "choose your name" card: a text field with live checks. The rules run here as you type (the same code the
//! server uses); once a name passes, the server is asked whether it is free (after a short pause in typing), and
//! taken names come with free suggestions to tap.

use bevy::prelude::*;
use tol_core::names;

use crate::{
    api::{Api, Command, Session},
    hud::HudRect,
    textinput::{Charset, Edited, Focus, TextField, spawn_field},
    theme,
    ui::{Action, DIM, INK, Tappable},
};

/// Wait this long after the last keystroke before asking the server.
const PAUSE: f32 = 0.4;
const GOOD: Color = Color::srgb(0.55, 0.85, 0.45);
const BAD: Color = Color::srgb(0.95, 0.5, 0.42);

/// A tap on one of the card's buttons, waiting for `drive` to act on it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Click {
    Confirm,
    Later,
    Suggest(usize),
}

#[derive(Resource, Default)]
pub struct NamePrompt {
    pub open: bool,
    pub click: Option<Click>,
}

#[derive(Component)]
struct NameRoot;
#[derive(Component)]
struct NameField;
#[derive(Component)]
struct NoteText;
#[derive(Component)]
struct ConfirmButton;
#[derive(Component)]
struct SuggestRow;

pub struct NameScreenPlugin;

impl Plugin for NameScreenPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(NamePrompt {
            open: std::env::var_os("TOL_NAME").is_some(),
            click: None,
        })
        .add_systems(Update, (build, drive).chain());
    }
}

/// Open the card when the player has no name yet.
pub fn ask_if_unnamed(session: &Session, prompt: &mut NamePrompt) {
    if session.state.profile.as_ref().is_some_and(|p| !p.name_set) {
        prompt.open = true;
    }
}

fn build(
    mut commands: Commands,
    prompt: Res<NamePrompt>,
    roots: Query<Entity, With<NameRoot>>,
    mut focus: ResMut<Focus>,
) {
    let present = !roots.is_empty();
    if prompt.open == present {
        return;
    }
    for e in &roots {
        commands.entity(e).despawn();
    }
    if !prompt.open {
        focus.0 = None;
        return;
    }
    let initial = std::env::var("TOL_TYPE").unwrap_or_default();
    commands
        .spawn((
            NameRoot,
            HudRect,
            Tappable {
                action: Action::Noop,
                enabled: true,
            },
            GlobalZIndex(900),
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                // near the top, so the soft keyboard leaves the field in sight
                align_items: AlignItems::FlexStart,
                padding: UiRect::top(Val::Px(18.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.62)),
        ))
        .with_children(|root| {
            root.spawn((
                Tappable {
                    action: Action::Noop,
                    enabled: true,
                },
                theme::panel(),
                Node {
                    width: Val::Px(360.0),
                    max_width: Val::Percent(92.0),
                    padding: UiRect {
                        left: Val::Px(24.0),
                        right: Val::Px(24.0),
                        top: Val::Px(22.0),
                        bottom: Val::Px(34.0),
                    },
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(8.0),
                    ..default()
                },
            ))
            .with_children(|card| {
                card.spawn((
                    Text::new("Choose your name"),
                    TextFont::from_font_size(22.0),
                    TextColor(Color::srgb(0.93, 0.74, 0.30)),
                ));
                card.spawn((
                    Text::new(
                        "Other players will see it on the map, in chat and on the leaderboards.",
                    ),
                    TextFont::from_font_size(12.0),
                    TextColor(DIM),
                ));
                let field = spawn_field(card, "Tap to type a name", 16, Charset::Name, &initial);
                card.commands().entity(field).insert(NameField);
                card.spawn((
                    NoteText,
                    Text::new(" "),
                    TextFont::from_font_size(13.0),
                    TextColor(DIM),
                ));
                card.spawn((
                    SuggestRow,
                    Node {
                        flex_wrap: FlexWrap::Wrap,
                        column_gap: Val::Px(6.0),
                        row_gap: Val::Px(6.0),
                        ..default()
                    },
                ));
                card.spawn(Node {
                    column_gap: Val::Px(8.0),
                    margin: UiRect::top(Val::Px(4.0)),
                    ..default()
                })
                .with_children(|row| {
                    for (label, click, confirm) in [
                        ("Confirm", Click::Confirm, true),
                        ("Later", Click::Later, false),
                    ] {
                        let mut button = row.spawn((
                            Tappable {
                                action: if confirm {
                                    Action::NameConfirm
                                } else {
                                    Action::NameLater
                                },
                                enabled: !confirm,
                            },
                            theme::button(!confirm),
                            Node {
                                flex_grow: 1.0,
                                height: Val::Px(40.0),
                                justify_content: JustifyContent::Center,
                                align_items: AlignItems::Center,
                                ..default()
                            },
                        ));
                        let _ = click;
                        if confirm {
                            button.insert(ConfirmButton);
                        }
                        button.with_child((
                            Text::new(label),
                            TextFont::from_font_size(16.0),
                            TextColor(INK),
                        ));
                    }
                });
            });
        });
}

/// Live checks, the server question, suggestions, and the card's buttons.
#[allow(clippy::too_many_arguments)]
fn drive(
    mut commands: Commands,
    time: Res<Time>,
    api: Res<Api>,
    session: Res<Session>,
    mut prompt: ResMut<NamePrompt>,
    mut focus: ResMut<Focus>,
    mut field: Query<(&mut TextField, &mut Edited), With<NameField>>,
    mut note: Query<(&mut Text, &mut TextColor), With<NoteText>>,
    mut confirm: Query<(&mut Tappable, &mut theme::Skin), With<ConfirmButton>>,
    suggestions: Query<Entity, With<SuggestRow>>,
    mut state: Local<(String, f32, String, bool)>,
) {
    if !prompt.open {
        return;
    }
    let Ok((mut field, mut edited)) = field.single_mut() else {
        return;
    };
    let now = time.elapsed_secs();
    // the name is saved: done
    if session.state.profile.as_ref().is_some_and(|p| p.name_set) && state.3 {
        prompt.open = false;
        *state = Default::default();
        return;
    }
    let (last_asked, last_edit, shown_for, _) = &mut *state;
    if edited.0 {
        edited.0 = false;
        *last_edit = now;
    }
    let value = field.value.trim().to_owned();
    let (mut ok, mut text, mut colour) = (false, " ".to_owned(), DIM);
    let mut chips: Vec<String> = Vec::new();
    match names::validate(&value) {
        Err(error) => {
            if !value.is_empty() {
                text = error.message();
                colour = BAD;
            }
        }
        Ok(name) => {
            let answer = session
                .state
                .name_check
                .as_ref()
                .filter(|(asked, _)| *asked == name)
                .map(|(_, a)| a.clone());
            match answer {
                Some(a) if a.available => {
                    ok = true;
                    text = "Available".to_owned();
                    colour = GOOD;
                }
                Some(a) => {
                    text = a.reason.unwrap_or_else(|| "That name is taken.".to_owned());
                    colour = BAD;
                    chips = a.suggestions;
                }
                None => {
                    text = "Checking...".to_owned();
                    if *last_asked != name && now - *last_edit >= PAUSE {
                        api.send(Command::CheckName { name: name.clone() });
                        *last_asked = name;
                    }
                }
            }
        }
    }
    if let Ok((mut t, mut c)) = note.single_mut() {
        if t.0 != text {
            t.0 = text;
        }
        c.0 = colour;
    }
    if let Ok((mut button, mut image)) = confirm.single_mut() {
        button.enabled = ok;
        *image = theme::button(ok);
    }
    // suggestion chips: rebuilt when the list changes
    let key = chips.join("|");
    if *shown_for != key {
        *shown_for = key;
        if let Ok(row) = suggestions.single() {
            commands.entity(row).despawn_related::<Children>();
            commands.entity(row).with_children(|row| {
                for (i, name) in chips.iter().enumerate() {
                    row.spawn((
                        Tappable {
                            action: Action::NameSuggest(i),
                            enabled: true,
                        },
                        theme::button(true),
                        Node {
                            padding: UiRect::axes(Val::Px(14.0), Val::Px(6.0)),
                            ..default()
                        },
                    ))
                    .with_child((
                        Text::new(name.clone()),
                        TextFont::from_font_size(14.0),
                        TextColor(INK),
                    ));
                }
            });
        }
    }
    // taps on the card's buttons
    if let Some(click) = prompt.click.take() {
        match click {
            Click::Confirm if ok => {
                api.send(Command::SetName {
                    name: value.clone(),
                });
                state.3 = true;
                focus.0 = None;
            }
            Click::Later => {
                prompt.open = false;
                *state = Default::default();
            }
            Click::Suggest(i) => {
                if let Some(name) = session
                    .state
                    .name_check
                    .as_ref()
                    .and_then(|(_, a)| a.suggestions.get(i))
                {
                    field.value = name.clone();
                    edited.0 = true;
                }
            }
            Click::Confirm => {}
        }
    }
}
