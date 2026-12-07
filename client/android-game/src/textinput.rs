//! A text field: tap it to focus (the soft keyboard opens on Android), type, backspace, Enter to leave it.
//!
//! The field is a node with a [`TextField`]; its text child shows the value, a blinking caret while focused, or the
//! placeholder while empty. Keys come from `KeyboardInput` (hardware keyboard and the soft keyboard's key events)
//! and `Ime::Commit` (composed text). One field has focus at a time ([`Focus`]).

use bevy::{
    input::keyboard::{Key, KeyboardInput},
    prelude::*,
    window::{Ime, PrimaryWindow},
};

use crate::{
    native_input,
    ui::{Action, DIM, INK, Tappable},
};

/// Which characters a field takes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Charset {
    /// Letters, digits, `_` and space (a name).
    Name,
    /// Any printable text (a bio).
    #[allow(dead_code)]
    Text,
}

impl Charset {
    fn takes(self, c: char) -> bool {
        match self {
            Self::Name => c.is_ascii_alphanumeric() || c == '_' || c == ' ',
            Self::Text => !c.is_control(),
        }
    }
}

#[derive(Component)]
pub struct TextField {
    pub value: String,
    pub max: usize,
    pub charset: Charset,
    pub placeholder: &'static str,
}

/// The text inside a field.
#[derive(Component)]
struct FieldText(Entity);

/// The field that has the keyboard, if any.
#[derive(Resource, Default)]
pub struct Focus(pub Option<Entity>);

/// The field a native dialog was opened for.
#[derive(Resource, Default)]
struct Asked(Option<Entity>);

/// Set by a field when its text changed (the owner of the field reads and clears it).
#[derive(Component, Default)]
pub struct Edited(pub bool);

pub struct TextInputPlugin;

impl Plugin for TextInputPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Focus>()
            .init_resource::<Asked>()
            .add_systems(
                Update,
                (apply_focus, take_dialog_answer, type_text, show_text).chain(),
            );
    }
}

/// Spawn a field under `parent`; returns its entity (to read `TextField.value` or to focus it).
pub fn spawn_field(
    parent: &mut ChildSpawnerCommands,
    placeholder: &'static str,
    max: usize,
    charset: Charset,
    initial: &str,
) -> Entity {
    let mut entity = parent.spawn((
        TextField {
            value: initial.to_owned(),
            max,
            charset,
            placeholder,
        },
        Edited(true),
        Node {
            width: Val::Percent(100.0),
            min_height: Val::Px(38.0),
            padding: UiRect::axes(Val::Px(12.0), Val::Px(8.0)),
            border: UiRect::all(Val::Px(2.0)),
            align_items: AlignItems::Center,
            ..default()
        },
        BackgroundColor(Color::srgb(0.10, 0.075, 0.05)),
        BorderColor::all(Color::srgb(0.45, 0.32, 0.15)),
    ));
    let id = entity.id();
    entity.insert(Tappable {
        action: Action::FocusField(id),
        enabled: true,
    });
    entity.with_child((
        FieldText(id),
        Text::new(""),
        TextFont::from_font_size(18.0),
        TextColor(INK),
    ));
    id
}

/// Focus changes: highlight the border. On Android the field asks for a native dialog (and gives the focus back);
/// elsewhere it types directly.
fn apply_focus(
    mut focus: ResMut<Focus>,
    mut asked: ResMut<Asked>,
    fields: Query<(Entity, &TextField)>,
    mut borders: Query<(Entity, &mut BorderColor), With<TextField>>,
    mut window: Query<&mut Window, With<PrimaryWindow>>,
    mut last: Local<Option<Option<Entity>>>,
) {
    if native_input::AVAILABLE
        && let Some(target) = focus.0
    {
        if let Ok((_, field)) = fields.get(target)
            && native_input::prompt(field.placeholder, &field.value, field.max)
        {
            asked.0 = Some(target);
        }
        focus.0 = None;
    }
    if *last == Some(focus.0) {
        return;
    }
    *last = Some(focus.0);
    for (e, mut border) in &mut borders {
        *border = BorderColor::all(if Some(e) == focus.0 {
            Color::srgb(0.93, 0.74, 0.30)
        } else {
            Color::srgb(0.45, 0.32, 0.15)
        });
    }
    if let Ok(mut window) = window.single_mut() {
        window.ime_enabled = focus.0.is_some();
    }
}

/// The text a native dialog returned goes into the field it was opened for.
fn take_dialog_answer(mut asked: ResMut<Asked>, mut fields: Query<(&mut TextField, &mut Edited)>) {
    let Some((text, ok)) = native_input::take_answer() else {
        return;
    };
    let Some(target) = asked.0.take() else {
        return;
    };
    if let (true, Ok((mut field, mut edited))) = (ok, fields.get_mut(target)) {
        field.value = text
            .chars()
            .filter(|c| field.charset.takes(*c))
            .take(field.max)
            .collect();
        edited.0 = true;
    }
}

/// Type into the focused field.
fn type_text(
    mut keys: MessageReader<KeyboardInput>,
    mut ime: MessageReader<Ime>,
    mut focus: ResMut<Focus>,
    mut fields: Query<(&mut TextField, &mut Edited)>,
) {
    let Some(target) = focus.0 else {
        keys.clear();
        ime.clear();
        return;
    };
    let Ok((mut field, mut edited)) = fields.get_mut(target) else {
        focus.0 = None;
        return;
    };
    let push = |field: &mut TextField, text: &str| {
        for c in text.chars().filter(|c| field.charset.takes(*c)) {
            if field.value.chars().count() < field.max {
                field.value.push(c);
            }
        }
    };
    for event in keys.read() {
        if !event.state.is_pressed() {
            continue;
        }
        match &event.logical_key {
            Key::Backspace => {
                field.value.pop();
            }
            Key::Enter | Key::Escape => focus.0 = None,
            _ => {
                if let Some(text) = &event.text {
                    push(&mut field, text);
                }
            }
        }
        edited.0 = true;
    }
    for event in ime.read() {
        if let Ime::Commit { value, .. } = event {
            push(&mut field, value);
            edited.0 = true;
        }
    }
}

/// Show the value (with a caret while focused) or the placeholder.
fn show_text(
    time: Res<Time>,
    focus: Res<Focus>,
    fields: Query<(&TextField, &Edited)>,
    mut texts: Query<(&FieldText, &mut Text, &mut TextColor)>,
) {
    let caret = ((time.elapsed_secs() * 2.0) as u32).is_multiple_of(2);
    for (FieldText(owner), mut text, mut colour) in &mut texts {
        let Ok((field, _)) = fields.get(*owner) else {
            continue;
        };
        let focused = focus.0 == Some(*owner);
        let shown = if field.value.is_empty() && !focused {
            colour.0 = DIM;
            field.placeholder.to_owned()
        } else {
            colour.0 = INK;
            format!(
                "{}{}",
                field.value,
                if focused && caret { "|" } else { " " }
            )
        };
        if text.0 != shown {
            text.0 = shown;
        }
    }
}
