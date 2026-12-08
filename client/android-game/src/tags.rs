//! Name tags in the world: a small callout over every town hall in sight ("<Name>'s Village", level, ally or war
//! badge, an online dot), over rival armies and over other players' builders. Mine are blue, everybody else's red.
//! The tags are UI labels placed each frame from the world position (so they stay crisp and the same size at every
//! zoom); the nearest few are shown, and they never take taps.

use std::collections::HashMap;

use bevy::{prelude::*, window::PrimaryWindow};
use tol_protocol::presence::RemoteCrewDto;
use uuid::Uuid;

use crate::{
    api::{Api, Session},
    world::tile_pos,
};

const MAX_TAGS: usize = 14;
const BLUE: Color = Color::srgb(0.35, 0.58, 0.95);
const RED: Color = Color::srgb(0.92, 0.36, 0.32);

/// One callout to show.
struct Want {
    at: Vec2,
    key: (u8, Uuid, u32),
    text: String,
    colour: Color,
    online: bool,
    small: bool,
}

#[derive(Component)]
struct Tag;

#[derive(Component)]
struct TagText;
#[derive(Component)]
struct TagDot;

#[derive(Default)]
struct Pool {
    tags: HashMap<(u8, Uuid, u32), Entity>,
    crews: Vec<RemoteCrewDto>,
    seen: u64,
}

pub struct TagsPlugin;

impl Plugin for TagsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, place_tags);
    }
}

#[allow(clippy::too_many_arguments)]
fn place_tags(
    mut commands: Commands,
    session: Res<Session>,
    api: Res<Api>,
    window: Query<&Window, With<PrimaryWindow>>,
    camera: Query<(&Camera, &GlobalTransform), With<Camera2d>>,
    ui_scale: Res<UiScale>,
    mut pool: Local<Pool>,
    mut nodes: Query<(&mut Node, &mut BorderColor, &mut Visibility), With<Tag>>,
    mut texts: Query<&mut Text, With<TagText>>,
    children: Query<&Children>,
) {
    let (Ok(window), Ok((cam, cam_t))) = (window.single(), camera.single()) else {
        return;
    };
    let s = &session.state;
    if let Some(crews) = api.crews_since(&mut pool.seen) {
        pool.crews = crews;
    }
    let name_of = |id: Uuid| -> String {
        s.vision
            .as_ref()
            .and_then(|v| v.players.iter().find(|p| p.player_id == id))
            .map_or_else(|| "Player".to_owned(), |p| p.name.clone())
    };
    let tag_of = |id: Uuid| {
        s.vision
            .as_ref()
            .and_then(|v| v.players.iter().find(|p| p.player_id == id))
    };
    let mut wants: Vec<Want> = Vec::new();
    // my own village
    if let (Some((q, r)), Some(me)) = (s.home, s.player_id) {
        let name = s
            .profile
            .as_ref()
            .filter(|p| p.name_set)
            .map_or_else(|| "Your".to_owned(), |p| p.display_name.clone());
        wants.push(Want {
            at: tile_pos((q, r)) + Vec2::new(0.0, 76.0),
            key: (0, me, 0),
            text: if name == "Your" {
                "Your Village".to_owned()
            } else {
                format!("{name}'s Village")
            },
            colour: BLUE,
            online: true,
            small: false,
        });
    }
    if let Some(v) = &s.vision {
        for t in &v.settlements {
            let who = tag_of(t.owner_player_id);
            let mut text = format!("{}'s Village", name_of(t.owner_player_id));
            text += &format!("  Lv {}", who.map_or(t.level, |w| w.level));
            match who.map(|w| w.relation.as_str()) {
                Some("ally") => text += "  ally",
                Some("war") => text += "  at war",
                _ => {}
            }
            if let Some(k) = who.and_then(|w| w.kingdom.as_ref()) {
                text += &format!("  [{k}]");
            }
            wants.push(Want {
                at: tile_pos((t.q, t.r)) + Vec2::new(0.0, 76.0),
                key: (1, t.owner_player_id, 0),
                text,
                colour: RED,
                online: who.is_some_and(|w| w.online),
                small: false,
            });
        }
    }
    for a in s.foreign_armies() {
        wants.push(Want {
            at: tile_pos((a.q, a.r)) + Vec2::new(0.0, 52.0),
            key: (2, a.id, 0),
            text: name_of(a.player_id),
            colour: RED,
            online: false,
            small: true,
        });
    }
    for crew in &pool.crews {
        if let Some(first) = crew.crew.first() {
            wants.push(Want {
                at: Vec2::new(first.x, first.y) + Vec2::new(0.0, 50.0),
                key: (3, crew.player_id, 0),
                text: name_of(crew.player_id),
                colour: RED,
                online: false,
                small: true,
            });
        }
    }
    // the nearest to the middle of the view
    let centre = cam_t.translation().truncate();
    wants.sort_by(|a, b| {
        a.at.distance_squared(centre)
            .total_cmp(&b.at.distance_squared(centre))
    });
    wants.truncate(MAX_TAGS);

    let scale = ui_scale.0.max(0.1);
    let mut used = Vec::new();
    for w in &wants {
        used.push(w.key);
        let Ok(vp) = cam.world_to_viewport(cam_t, w.at.extend(0.0)) else {
            continue;
        };
        let on_screen = vp.x > -40.0
            && vp.y > -40.0
            && vp.x < window.width() + 40.0
            && vp.y < window.height() + 40.0;
        let entity = *pool.tags.entry(w.key).or_insert_with(|| {
            commands
                .spawn((
                    Tag,
                    GlobalZIndex(50),
                    Node {
                        position_type: PositionType::Absolute,
                        padding: UiRect::axes(Val::Px(8.0), Val::Px(3.0)),
                        column_gap: Val::Px(5.0),
                        align_items: AlignItems::Center,
                        border: UiRect::all(Val::Px(1.5)),
                        border_radius: BorderRadius::all(Val::Px(9.0)),
                        ..default()
                    },
                    UiTransform::from_translation(Val2::percent(-50.0, -100.0)),
                    BackgroundColor(Color::srgba(0.08, 0.06, 0.04, 0.82)),
                    BorderColor::all(w.colour),
                ))
                .with_children(|tag| {
                    tag.spawn((
                        TagDot,
                        Node {
                            width: Val::Px(8.0),
                            height: Val::Px(8.0),
                            border_radius: BorderRadius::all(Val::Px(4.0)),
                            ..default()
                        },
                        BackgroundColor(Color::srgb(0.4, 0.9, 0.45)),
                    ));
                    tag.spawn((
                        TagText,
                        Text::new(w.text.clone()),
                        TextFont::from_font_size(if w.small { 11.0 } else { 13.0 }),
                        TextColor(Color::srgb(0.96, 0.92, 0.80)),
                    ));
                })
                .id()
        });
        if let Ok((mut node, mut border, mut vis)) = nodes.get_mut(entity) {
            node.left = Val::Px(vp.x / scale);
            node.top = Val::Px(vp.y / scale);
            *border = BorderColor::all(w.colour);
            *vis = if on_screen {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
        }
        if let Ok(kids) = children.get(entity) {
            for kid in kids.iter() {
                if let Ok(mut text) = texts.get_mut(kid)
                    && text.0 != w.text
                {
                    text.0.clone_from(&w.text);
                }
            }
            if let Some(dot) = kids.first() {
                commands.entity(*dot).insert(if w.online {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                });
            }
        }
    }
    // tags that are no longer wanted go
    pool.tags.retain(|key, entity| {
        if used.contains(key) {
            return true;
        }
        commands.entity(*entity).despawn();
        false
    });
}
