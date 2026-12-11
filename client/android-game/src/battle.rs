//! Live battles: one WebSocket (`/api/v1/battles/live/ws`) on its own thread, and a full-screen battle card.
//!
//! Being connected is what marks the player present, so a clash involving them opens as a live battle instead of
//! being fought headless. The server sends `LiveServerMessage` JSON (waiting, battle opened, snapshots at 20 per
//! second, finished); the only thing that goes up is `LiveClientMessage`: an order for one of my squads. The card
//! draws the arena from the snapshot (squads as unit icons at their positions, mine gold, theirs red) and offers
//! Advance / Hold / Retreat / Focus / Ability per unit kind. Nothing is simulated here: the server decides.
//! `TOL_BATTLE=1` opens the card on a made-up snapshot (for screenshots, no server needed).

use std::{
    io::ErrorKind,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use bevy::prelude::*;
use tol_core::realtime::{self, ARENA_H, ARENA_W, Order, Side, Snapshot, SquadView};
use tol_model::UnitKind;
use tol_protocol::{LiveClientMessage, LiveServerMessage};
use tungstenite::{Message, client::IntoClientRequest, stream::MaybeTlsStream};
use uuid::Uuid;

use crate::{
    api::Api,
    hud::{HudRect, Icons},
    ui::{Action, DIM, INK, Tappable, button, text_line, unit_name},
};

/// What the game thread and the battle connection share.
#[derive(Default)]
pub struct BattleShared {
    /// The battle I am in and my side, while one is open.
    pub battle: Option<(Uuid, Side)>,
    pub snapshot: Option<Snapshot>,
    pub finished: bool,
    /// The server's last complaint about an order.
    pub error: Option<String>,
    /// Orders waiting to go up.
    pub outbox: Vec<LiveClientMessage>,
    /// The player put the card away (until the next battle opens).
    pub closed: bool,
    /// Moves on every change the card should show.
    pub seq: u64,
}

/// A tap on the battle card.
#[derive(Clone, Copy)]
pub enum BattleClick {
    Order(UnitKind, realtime::Action),
    /// Put the card away (after the battle; during it the card stays).
    Close,
}

const READ_WAIT: Duration = Duration::from_millis(50);

/// Keep the battle socket open while a token exists (the token comes from the world connection's shared state).
pub fn spawn(
    base: String,
    token: impl Fn() -> Option<String> + Send + 'static,
    shared: Arc<Mutex<BattleShared>>,
) {
    let _ = thread::Builder::new()
        .name("tol-battle".into())
        .spawn(move || {
            loop {
                match token() {
                    Some(token) => {
                        let _ = serve(&base, &token, &shared);
                        thread::sleep(Duration::from_secs(3));
                    }
                    None => thread::sleep(Duration::from_millis(500)),
                }
            }
        });
}

fn serve(
    base: &str,
    token: &str,
    shared: &Arc<Mutex<BattleShared>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let url = format!(
        "{}/api/v1/battles/live/ws",
        base.trim_end_matches('/').replacen("http", "ws", 1)
    );
    let mut request = url.into_client_request()?;
    request
        .headers_mut()
        .insert("Authorization", format!("Bearer {token}").parse()?);
    let (mut socket, _) = tungstenite::connect(request)?;
    if let MaybeTlsStream::Plain(stream) = socket.get_mut() {
        stream.set_read_timeout(Some(READ_WAIT))?;
        stream.set_nodelay(true)?;
    }
    loop {
        let orders = std::mem::take(&mut shared.lock().map_err(|_| "poisoned")?.outbox);
        for order in orders {
            socket.send(Message::text(serde_json::to_string(&order)?))?;
        }
        match socket.read() {
            Ok(Message::Text(text)) => {
                if let Ok(message) = serde_json::from_str::<LiveServerMessage>(&text) {
                    apply(shared, message);
                }
            }
            Ok(Message::Close(_)) => return Ok(()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

fn apply(shared: &Arc<Mutex<BattleShared>>, message: LiveServerMessage) {
    let Ok(mut s) = shared.lock() else {
        return;
    };
    match message {
        LiveServerMessage::Waiting => return,
        LiveServerMessage::Battle {
            battle_id,
            side,
            snapshot,
        } => {
            s.battle = Some((battle_id, side));
            s.snapshot = snapshot;
            s.finished = false;
            s.closed = false;
            s.error = None;
        }
        LiveServerMessage::Snapshot { snapshot, .. } => {
            s.finished = snapshot.finished;
            s.snapshot = Some(snapshot);
        }
        LiveServerMessage::Finished { .. } => s.finished = true,
        LiveServerMessage::Error { message } => s.error = Some(message),
    }
    s.seq += 1;
}

// ------------------------------------------------------------------------------------------------ the card

#[derive(Component)]
struct BattleCard;

/// The arena node, whose children are the squads (rebuilt with every snapshot).
#[derive(Component)]
struct Arena;

#[derive(Component)]
struct BattleStatus;

const ARENA_PX_W: f32 = 520.0;
const ARENA_PX_H: f32 = ARENA_PX_W * ARENA_H as f32 / ARENA_W as f32;
const MINE: Color = Color::srgb(0.95, 0.78, 0.3);
const THEIRS: Color = Color::srgb(0.9, 0.35, 0.3);

pub struct BattlePlugin;

impl Plugin for BattlePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, mock_when_asked)
            .add_systems(Update, show_battle);
    }
}

/// `TOL_BATTLE=1`: a made-up battle to look at.
fn mock_when_asked(api: Res<Api>) {
    if std::env::var_os("TOL_BATTLE").is_none() {
        return;
    }
    let squad = |side, kind, count, x, y| SquadView {
        side,
        kind,
        militia: false,
        count,
        hp_percent: 80,
        x,
        y,
        order: Order::Advance,
        ability_active: false,
        ability_ready_in_ticks: 40,
        escaped: false,
    };
    api.battle_mock(
        Side::Attacker,
        Snapshot {
            tick: 200,
            ticks_left: realtime::MAX_TICKS - 200,
            finished: false,
            squads: vec![
                squad(Side::Attacker, UnitKind::Spearman, 10, 1_200, 1_000),
                squad(Side::Attacker, UnitKind::Archer, 5, 700, 1_500),
                squad(Side::Attacker, UnitKind::Cavalry, 5, 1_500, 600),
                squad(Side::Defender, UnitKind::Spearman, 8, 2_800, 1_100),
                squad(Side::Defender, UnitKind::Archer, 5, 3_300, 1_400),
            ],
        },
    );
}

#[allow(clippy::too_many_lines)]
fn show_battle(
    mut commands: Commands,
    api: Res<Api>,
    icons: Res<Icons>,
    card: Query<Entity, With<BattleCard>>,
    mut seen: Local<u64>,
) {
    let Some(view) = api.battle_view(&mut seen) else {
        return;
    };
    for entity in &card {
        commands.entity(entity).despawn();
    }
    let (Some((_, side)), Some(snapshot)) = (view.battle, view.snapshot) else {
        return;
    };
    if view.closed {
        return;
    }
    let mine = |squad: &SquadView| squad.side == side;
    commands
        .spawn((
            BattleCard,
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
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(Color::srgba(0.02, 0.015, 0.01, 0.6)),
        ))
        .with_children(|backdrop| {
            backdrop
                .spawn((
                    crate::theme::Skin::Panel,
                    Node {
                        width: Val::Px(ARENA_PX_W + 220.0),
                        flex_direction: FlexDirection::Row,
                        column_gap: Val::Px(10.0),
                        padding: UiRect::all(Val::Px(12.0)),
                        ..default()
                    },
                ))
                .with_children(|card| {
                    // the field
                    card.spawn((
                        Arena,
                        Node {
                            width: Val::Px(ARENA_PX_W),
                            height: Val::Px(ARENA_PX_H),
                            ..default()
                        },
                        BackgroundColor(Color::srgb(0.36, 0.45, 0.26)),
                    ))
                    .with_children(|field| {
                        for squad in snapshot.squads.iter().filter(|s| s.count > 0 && !s.escaped) {
                            let left = squad.x as f32 / ARENA_W as f32 * ARENA_PX_W - 18.0;
                            let top = squad.y as f32 / ARENA_H as f32 * ARENA_PX_H - 18.0;
                            let tint = if mine(squad) { MINE } else { THEIRS };
                            field
                                .spawn((Node {
                                    position_type: PositionType::Absolute,
                                    left: Val::Px(left),
                                    top: Val::Px(top),
                                    flex_direction: FlexDirection::Column,
                                    align_items: AlignItems::Center,
                                    ..default()
                                },))
                                .with_children(|token| {
                                    let icon = match squad.kind {
                                        UnitKind::Spearman => "defend",
                                        UnitKind::Archer => "attack",
                                        UnitKind::Cavalry => "march",
                                    };
                                    token
                                        .spawn((
                                            Node {
                                                padding: UiRect::all(Val::Px(2.0)),
                                                border: UiRect::all(Val::Px(2.0)),
                                                ..default()
                                            },
                                            BorderColor::all(tint),
                                            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.35)),
                                        ))
                                        .with_children(|frame| {
                                            frame.spawn(icons.node_sized("military", icon, 26.0));
                                        });
                                    token.spawn((
                                        Text::new(format!("{} {}%", squad.count, squad.hp_percent)),
                                        TextFont::from_font_size(10.0),
                                        TextColor(tint),
                                    ));
                                });
                        }
                    });
                    // the orders
                    card.spawn(Node {
                        width: Val::Px(200.0),
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(4.0),
                        ..default()
                    })
                    .with_children(|side_panel| {
                        let seconds = snapshot.ticks_left / realtime::TICKS_PER_SECOND;
                        let title = if snapshot.finished || view.finished {
                            "Battle over".to_owned()
                        } else {
                            format!("Live battle  {}:{:02}", seconds / 60, seconds % 60)
                        };
                        side_panel.spawn((
                            BattleStatus,
                            Text::new(title),
                            TextFont::from_font_size(16.0),
                            TextColor(INK),
                        ));
                        if let Some(error) = &view.error {
                            text_line(side_panel, error.clone(), 12.0, THEIRS);
                        }
                        if snapshot.finished || view.finished {
                            let alive = |s: Side| {
                                snapshot
                                    .squads
                                    .iter()
                                    .filter(|q| q.side == s && !q.escaped)
                                    .map(|q| i64::from(q.count))
                                    .sum::<i64>()
                            };
                            let won = alive(side) > 0 && alive(side.other()) == 0;
                            text_line(
                                side_panel,
                                if won {
                                    "Victory. The report is in the feed."
                                } else {
                                    "The fight is over. The report is in the feed."
                                },
                                13.0,
                                DIM,
                            );
                            button(
                                side_panel,
                                Action::Battle(BattleClick::Close),
                                true,
                                "Close",
                                None,
                                Val::Percent(100.0),
                            );
                            return;
                        }
                        let target = snapshot
                            .squads
                            .iter()
                            .find(|s| !mine(s) && s.count > 0 && !s.escaped)
                            .map(|s| s.kind);
                        for squad in snapshot
                            .squads
                            .iter()
                            .filter(|s| mine(s) && s.count > 0 && !s.escaped && !s.militia)
                        {
                            text_line(
                                side_panel,
                                format!("{} ({})", unit_name(squad.kind), squad.count),
                                13.0,
                                INK,
                            );
                            side_panel
                                .spawn(Node {
                                    flex_wrap: FlexWrap::Wrap,
                                    column_gap: Val::Px(3.0),
                                    row_gap: Val::Px(3.0),
                                    ..default()
                                })
                                .with_children(|row| {
                                    let mut order =
                                        |label: &str, action: realtime::Action, on: bool| {
                                            button(
                                                row,
                                                Action::Battle(BattleClick::Order(
                                                    squad.kind, action,
                                                )),
                                                on,
                                                label,
                                                None,
                                                Val::Px(62.0),
                                            );
                                        };
                                    order(
                                        "Advance",
                                        realtime::Action::Order {
                                            order: Order::Advance,
                                        },
                                        squad.order != Order::Advance,
                                    );
                                    order(
                                        "Hold",
                                        realtime::Action::Order { order: Order::Hold },
                                        squad.order != Order::Hold,
                                    );
                                    order(
                                        "Retreat",
                                        realtime::Action::Order {
                                            order: Order::Retreat,
                                        },
                                        squad.order != Order::Retreat,
                                    );
                                    if let Some(target) = target {
                                        order(
                                            "Focus",
                                            realtime::Action::Order {
                                                order: Order::Focus { target },
                                            },
                                            true,
                                        );
                                    }
                                    order(
                                        if squad.ability_ready_in_ticks > 0 {
                                            "Ability..."
                                        } else {
                                            "Ability"
                                        },
                                        realtime::Action::Ability,
                                        squad.ability_ready_in_ticks == 0 && !squad.ability_active,
                                    );
                                });
                        }
                    });
                });
        });
}

/// What the card needs from the shared state, copied out under the lock.
pub struct BattleView {
    pub battle: Option<(Uuid, Side)>,
    pub snapshot: Option<Snapshot>,
    pub finished: bool,
    pub error: Option<String>,
    pub closed: bool,
}

impl BattleShared {
    pub fn view(&self) -> BattleView {
        BattleView {
            battle: self.battle,
            snapshot: self.snapshot.clone(),
            finished: self.finished,
            error: self.error.clone(),
            closed: self.closed,
        }
    }
}
