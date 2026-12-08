//! The card on another player's town hall: who they are, and what you can do about it (profile, chat, alliance,
//! attack). Tapping a rival town hall on the map opens it; alliance and attack ask for one confirmation first.

use bevy::prelude::*;
use tol_model::{ArmyId, ArmyStatus};
use uuid::Uuid;

use crate::{
    api::{Api, Command, Session},
    hud::Icons,
    ui::{Action, DIM, INK, button, text_line},
};

#[derive(Clone, Copy, PartialEq)]
pub enum TownClick {
    Profile,
    Chat,
    Ally,
    AllyYes,
    Break(Uuid),
    AttackAsk,
    Army(ArmyId),
    AttackYes,
    Back,
}

#[derive(Clone, Copy, PartialEq, Default)]
enum Mode {
    #[default]
    Main,
    ConfirmAlly,
    PickArmy,
    ConfirmAttack(ArmyId),
}

#[derive(Resource, Default)]
pub struct TownCard {
    pub who: Option<Uuid>,
    at: (i32, i32),
    mode: Mode,
    pub click: Option<TownClick>,
}

impl TownCard {
    pub fn open(&mut self, who: Uuid, at: (i32, i32)) {
        self.who = Some(who);
        self.at = at;
        self.mode = Mode::Main;
    }
}

#[derive(Component)]
struct TownRoot;

pub struct TownPlugin;

impl Plugin for TownPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TownCard>()
            .add_systems(Update, (act, rebuild).chain());
    }
}

/// Handle a tap on the card.
fn act(
    api: Res<Api>,
    session: Res<Session>,
    mut town: ResMut<TownCard>,
    mut side: ResMut<crate::sidebar::Sidebar>,
    mut menu: ResMut<crate::menu::Menu>,
) {
    let Some(click) = town.click.take() else {
        return;
    };
    let Some(who) = town.who else {
        return;
    };
    match click {
        TownClick::Profile => {
            menu.tab = Some(crate::menu::Tab::Player);
            menu.view(who);
            api.send(Command::LoadPublic { id: who });
            town.who = None;
        }
        TownClick::Chat => {
            side.open = Some(crate::sidebar::Tab::Chat);
            side.chat = crate::sidebar::ChatTab::Direct;
            side.dm = Some(who);
            api.send(Command::DmWith(Some(who)));
            town.who = None;
        }
        TownClick::Ally => town.mode = Mode::ConfirmAlly,
        TownClick::AllyYes => {
            api.send(Command::Ally { target: who });
            town.mode = Mode::Main;
        }
        TownClick::Break(id) => {
            api.send(Command::BreakAlliance { id });
            town.mode = Mode::Main;
        }
        TownClick::AttackAsk => town.mode = Mode::PickArmy,
        TownClick::Army(id) => town.mode = Mode::ConfirmAttack(id),
        TownClick::AttackYes => {
            if let Mode::ConfirmAttack(army) = town.mode {
                let at_war = session
                    .state
                    .vision
                    .as_ref()
                    .and_then(|v| v.players.iter().find(|p| p.player_id == who))
                    .is_some_and(|p| p.relation == "war");
                api.send(Command::Attack {
                    target: who,
                    declare: !at_war,
                    army,
                    q: town.at.0,
                    r: town.at.1,
                });
                town.who = None;
            }
        }
        TownClick::Back => town.mode = Mode::Main,
    }
}

fn tap(click: TownClick) -> Action {
    Action::Town(click)
}

/// Build the card whenever what it shows changes.
fn rebuild(
    mut commands: Commands,
    town: Res<TownCard>,
    session: Res<Session>,
    icons: Res<Icons>,
    roots: Query<Entity, With<TownRoot>>,
    mut last: Local<Option<(Option<Uuid>, u8, u64)>>,
) {
    let mode_code = match town.mode {
        Mode::Main => 0,
        Mode::ConfirmAlly => 1,
        Mode::PickArmy => 2,
        Mode::ConfirmAttack(_) => 3,
    };
    let key = (town.who, mode_code, session.state.revision);
    if *last == Some(key) {
        return;
    }
    *last = Some(key);
    for e in &roots {
        commands.entity(e).despawn();
    }
    let Some(who) = town.who else {
        return;
    };
    let s = &session.state;
    let tag = s
        .vision
        .as_ref()
        .and_then(|v| v.players.iter().find(|p| p.player_id == who));
    let name = tag.map_or("Player", |t| t.name.as_str()).to_owned();
    let relation = tag.map_or("none", |t| t.relation.as_str());
    let pact = s
        .social
        .alliances
        .iter()
        .find(|a| a.status == "active" && (a.a_player_id == who || a.b_player_id == who))
        .map(|a| a.id);
    let pending_offer = s.social.offers.iter().any(|o| {
        o.status == "pending"
            && o.target_player_id == who
            && o.proposer_player_id == s.player_id.unwrap_or_default()
    });
    let idle: Vec<_> = s
        .armies
        .iter()
        .filter(|a| a.status == ArmyStatus::Idle)
        .collect();
    let card = crate::cards::spawn_card(&mut commands, TownRoot, Action::DismissCard, 380.0);
    commands.entity(card).with_children(|p| {
        // who they are
        p.spawn(Node {
            column_gap: Val::Px(12.0),
            align_items: AlignItems::Center,
            ..default()
        })
        .with_children(|head| {
            head.spawn(crate::menu::avatar_icon(&icons, tag.map_or(0, |t| t.avatar), 52.0));
            head.spawn(Node {
                flex_direction: FlexDirection::Column,
                flex_shrink: 1.0,
                min_width: Val::Px(0.0),
                ..default()
            })
            .with_children(|c| {
                text_line(c, format!("{name}'s Village"), 19.0, crate::sidebar::GOLD);
                let mut sub = format!("Level {}", tag.map_or(1, |t| t.level));
                if let Some(k) = tag.and_then(|t| t.kingdom.as_ref()) {
                    sub += &format!("  -  {k}");
                }
                if tag.is_some_and(|t| t.online) {
                    sub += "  -  online";
                }
                text_line(c, sub, 13.0, DIM);
                match relation {
                    "ally" => text_line(c, "Allied", 13.0, Color::srgb(0.55, 0.95, 0.55)),
                    "war" => text_line(c, "At war with you", 13.0, Color::srgb(1.0, 0.5, 0.45)),
                    _ => {}
                }
            });
        });
        match town.mode {
            Mode::Main => {
                button(p, tap(TownClick::Profile), true, "View profile", None, Val::Percent(100.0));
                button(p, tap(TownClick::Chat), true, "Chat", Some("a message to them".into()), Val::Percent(100.0));
                if let Some(id) = pact {
                    button(p, tap(TownClick::Break(id)), true, "Break alliance", Some("ends the pact".into()), Val::Percent(100.0));
                } else if pending_offer {
                    button(p, tap(TownClick::Back), false, "Alliance offered", Some("waiting for them".into()), Val::Percent(100.0));
                } else {
                    button(p, tap(TownClick::Ally), relation != "war", "Offer alliance", None, Val::Percent(100.0));
                }
                let (can, why) = if relation == "ally" {
                    (false, Some("you are allied".to_owned()))
                } else if idle.is_empty() {
                    (false, Some("no idle army".to_owned()))
                } else {
                    (true, None)
                };
                button(p, tap(TownClick::AttackAsk), can, "Attack", why, Val::Percent(100.0));
            }
            Mode::ConfirmAlly => {
                text_line(
                    p,
                    format!(
                        "Offer {name} a 72 hour pact? Each of you puts {} wood and {} gold in escrow; it comes back when the pact ends cleanly.",
                        tol_core::rules::ALLY_DEFAULT_WOOD,
                        tol_core::rules::ALLY_DEFAULT_GOLD
                    ),
                    14.0,
                    INK,
                );
                button(p, tap(TownClick::AllyYes), true, "Send the offer", None, Val::Percent(100.0));
                button(p, tap(TownClick::Back), true, "Not now", None, Val::Percent(100.0));
            }
            Mode::PickArmy => {
                text_line(p, "Send which army?", 15.0, INK);
                for a in &idle {
                    let t = &a.troops;
                    button(
                        p,
                        tap(TownClick::Army(a.id)),
                        true,
                        &a.name,
                        Some(format!("{} spear, {} archer, {} cav", t.spearmen, t.archers, t.cavalry)),
                        Val::Percent(100.0),
                    );
                }
                button(p, tap(TownClick::Back), true, "Back", None, Val::Percent(100.0));
            }
            Mode::ConfirmAttack(army) => {
                let army_name = s
                    .armies
                    .iter()
                    .find(|a| a.id == army)
                    .map_or("Your army", |a| a.name.as_str())
                    .to_owned();
                let words = if relation == "war" {
                    format!("You are already at war with {name}. {army_name} marches on their town hall.")
                } else {
                    format!("This declares war on {name}. A war lasts 24 hours (48 if the fighting goes on). {army_name} marches on their town hall; the server may refuse if they are out of range or far stronger.")
                };
                text_line(p, words, 14.0, INK);
                button(p, tap(TownClick::AttackYes), true, "Attack", Some("cannot be undone".into()), Val::Percent(100.0));
                button(p, tap(TownClick::Back), true, "Cancel", None, Val::Percent(100.0));
            }
        }
    });
}
