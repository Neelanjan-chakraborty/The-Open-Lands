//! Human-commanded real-time battles.
//!
//! The server owns the simulation: players only send orders, which are
//! validated, rate limited, applied at the next tick, and logged. A battle
//! begins the instant armies clash; if nobody is watching it is fought
//! headless at once, so nobody ever waits for a match. If a player is
//! connected, the fight is held open and run at 20 ticks per second; a human
//! can take over their side at any moment (the AI commands it until then).
//! Inputs and the command log are persisted, so a crash is recovered by
//! replaying the fight.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::{Postgres, Transaction};
use tokio::sync::broadcast;
use tol_core::{
    realtime::{self, Action, Battle, Command, Side, SimInput, Snapshot},
    worldgen,
};
use tol_model::{ArmyId, PlayerId, UnitKind};
use uuid::Uuid;

use crate::{MilitaryError, WorldService, military::BattleCtx};

const ORDERS_PER_SECOND: usize = 10;
const SNAPSHOT_EVERY_TICKS: i64 = 2;

#[derive(Debug)]
pub(crate) struct Session {
    battle: Battle,
    ctx: BattleCtx,
    commands: Vec<(i64, Command)>,
    queue: VecDeque<(Uuid, Command)>,
    accepted: VecDeque<(Uuid, i64)>,
    updates: broadcast::Sender<Snapshot>,
}

#[derive(Default, Debug)]
pub struct LiveRegistry {
    sessions: Mutex<HashMap<Uuid, Arc<Mutex<Session>>>>,
    presence: Mutex<HashMap<Uuid, usize>>,
    run_realtime: AtomicBool,
}

impl LiveRegistry {
    pub(crate) fn new(run_realtime: bool) -> Self {
        Self {
            run_realtime: AtomicBool::new(run_realtime),
            ..Self::default()
        }
    }

    fn is_present(&self, player: Uuid) -> bool {
        self.presence
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&player)
            .is_some_and(|count| *count > 0)
    }
}

/// Marks a player as connected for as long as it lives.
pub struct PresenceGuard {
    registry: Arc<LiveRegistry>,
    player: Uuid,
}

impl Drop for PresenceGuard {
    fn drop(&mut self) {
        let mut presence = self
            .registry
            .presence
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = presence.get_mut(&self.player) {
            *count = count.saturating_sub(1);
        }
    }
}

#[derive(Debug, Clone)]
pub struct LiveView {
    pub battle_id: Uuid,
    pub side: Side,
}

impl WorldService {
    /// Declare that `player` is connected (e.g. a WebSocket is open).
    #[must_use]
    pub fn presence(&self, player: PlayerId) -> PresenceGuard {
        *self
            .live
            .presence
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(player.as_uuid())
            .or_insert(0) += 1;
        PresenceGuard {
            registry: Arc::clone(&self.live),
            player: player.as_uuid(),
        }
    }

    pub(crate) fn live_wanted(&self, attacker: Uuid, defender: Uuid) -> bool {
        self.live.is_present(attacker) || self.live.is_present(defender)
    }

    /// The open battle this player is fighting in, if any.
    #[must_use]
    pub fn live_battle_of(&self, player: PlayerId) -> Option<LiveView> {
        let sessions = self
            .live
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        sessions.iter().find_map(|(id, session)| {
            let session = session.lock().unwrap_or_else(PoisonError::into_inner);
            let side = if session.ctx.attacker == player.as_uuid() {
                Side::Attacker
            } else if session.ctx.defender == player.as_uuid() {
                Side::Defender
            } else {
                return None;
            };
            Some(LiveView {
                battle_id: *id,
                side,
            })
        })
    }

    pub(crate) async fn begin_live(
        &self,
        mut tx: Transaction<'static, Postgres>,
        ctx: BattleCtx,
    ) -> Result<bool, MilitaryError> {
        let id = Uuid::now_v7();
        let mut frozen: Vec<Uuid> = ctx.defenders.iter().map(|a| a.id.as_uuid()).collect();
        frozen.push(ctx.army.id.as_uuid());
        sqlx::query(
            "UPDATE armies SET status = 'fighting', dest_q = NULL, dest_r = NULL, \
             departed_at = NULL, arrives_at = NULL WHERE id = ANY($1)",
        )
        .bind(&frozen)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO live_battles (id, world_id, attacker_player_id, defender_player_id, \
             attacker_army_id, ctx, started_at) VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(id)
        .bind(self.record().id)
        .bind(ctx.attacker)
        .bind(ctx.defender)
        .bind(ctx.army.id.as_uuid())
        .bind(serde_json::to_value(&ctx).map_err(|_| MilitaryError::Corrupt("battle context"))?)
        .bind(self.now())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        self.register_session(id, ctx, Vec::new());
        Ok(true)
    }

    fn register_session(&self, id: Uuid, ctx: BattleCtx, replay: Vec<(i64, Command)>) {
        let input = sim_input(&ctx, self.economy().military.variance_percent);
        let mut battle = Battle::new(&self.economy().military, input);
        let (updates, _) = broadcast::channel(64);
        let mut session = Session {
            battle: battle.clone(),
            ctx,
            commands: Vec::new(),
            queue: VecDeque::new(),
            accepted: VecDeque::new(),
            updates,
        };
        // Recovery: fast-forward through the stored commands.
        if !replay.is_empty() {
            battle.run(&replay);
            session.battle = battle;
            session.commands = replay;
        }
        self.live
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, Arc::new(Mutex::new(session)));
        if self.live.run_realtime.load(Ordering::Relaxed) {
            let service = self.clone();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_millis(50));
                loop {
                    interval.tick().await;
                    match service.advance_live(id, 1).await {
                        Ok(false) => {}
                        Ok(true) => break,
                        Err(error) => {
                            tracing::error!(error = ?error, "live battle runner failed");
                            break;
                        }
                    }
                }
            });
        }
    }

    fn session(&self, id: Uuid) -> Option<Arc<Mutex<Session>>> {
        self.live
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&id)
            .cloned()
    }

    #[must_use]
    pub fn subscribe_live(&self, id: Uuid) -> Option<broadcast::Receiver<Snapshot>> {
        self.session(id).map(|s| {
            s.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .updates
                .subscribe()
        })
    }

    #[must_use]
    pub fn live_snapshot(&self, id: Uuid) -> Option<Snapshot> {
        self.session(id).map(|s| {
            s.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .battle
                .snapshot()
        })
    }

    /// Queue an order from a participant. It is applied at the next tick.
    pub fn submit_live_command(
        &self,
        player: PlayerId,
        id: Uuid,
        squad: UnitKind,
        action: Action,
    ) -> Result<(), MilitaryError> {
        let session = self.session(id).ok_or(MilitaryError::NoLiveBattle)?;
        let mut session = session.lock().unwrap_or_else(PoisonError::into_inner);
        let side = if session.ctx.attacker == player.as_uuid() {
            Side::Attacker
        } else if session.ctx.defender == player.as_uuid() {
            Side::Defender
        } else {
            return Err(MilitaryError::NoLiveBattle);
        };
        let tick = session.battle.tick;
        let window = i64::try_from(ORDERS_PER_SECOND).unwrap_or(10);
        while session
            .accepted
            .front()
            .is_some_and(|(_, at)| *at <= tick - realtime::TICKS_PER_SECOND)
        {
            session.accepted.pop_front();
        }
        let mine = session
            .accepted
            .iter()
            .filter(|(who, _)| *who == player.as_uuid())
            .count();
        if i64::try_from(mine).unwrap_or(i64::MAX) >= window {
            return Err(MilitaryError::OrderRateLimited);
        }
        session.accepted.push_back((player.as_uuid(), tick));
        session.queue.push_back((
            player.as_uuid(),
            Command {
                side,
                squad,
                action,
            },
        ));
        Ok(())
    }

    /// Advance a battle by `ticks`. Returns `true` once it has finished and
    /// its result has been applied to the world.
    pub async fn advance_live(&self, id: Uuid, ticks: i64) -> Result<bool, MilitaryError> {
        let Some(session) = self.session(id) else {
            return Ok(true);
        };
        let mut accepted: Vec<(i64, Command)> = Vec::new();
        let finished = {
            let mut session = session.lock().unwrap_or_else(PoisonError::into_inner);
            for _ in 0..ticks {
                if session.battle.is_finished() {
                    break;
                }
                while let Some((_, command)) = session.queue.pop_front() {
                    let tick = session.battle.tick;
                    if session.battle.apply(command).is_ok() {
                        session.commands.push((tick, command));
                        accepted.push((tick, command));
                    }
                }
                session.battle.step();
                if session.battle.tick % SNAPSHOT_EVERY_TICKS == 0 || session.battle.is_finished() {
                    let snapshot = session.battle.snapshot();
                    let _ = session.updates.send(snapshot);
                }
            }
            session.battle.is_finished()
        };
        if !accepted.is_empty() {
            sqlx::query("UPDATE live_battles SET commands = commands || $2::jsonb WHERE id = $1")
                .bind(id)
                .bind(json!(accepted))
                .execute(self.pool())
                .await?;
        }
        if finished {
            self.finish_live(id).await?;
            self.live
                .sessions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&id);
        }
        Ok(finished)
    }

    /// Finish an open battle from its stored inputs and command log, and
    /// apply the result. Deterministic, so it is also how a crash recovers.
    pub(crate) async fn finish_live(&self, id: Uuid) -> Result<(), MilitaryError> {
        let row: Option<(serde_json::Value, serde_json::Value)> = sqlx::query_as(
            "SELECT ctx, commands FROM live_battles WHERE id = $1 AND status = 'open'",
        )
        .bind(id)
        .fetch_optional(self.pool())
        .await?;
        let Some((ctx, commands)) = row else {
            return Ok(());
        };
        let ctx: BattleCtx =
            serde_json::from_value(ctx).map_err(|_| MilitaryError::Corrupt("battle context"))?;
        let commands: Vec<(i64, Command)> = serde_json::from_value(commands)
            .map_err(|_| MilitaryError::Corrupt("battle commands"))?;

        let mut battle = Battle::new(
            &self.economy().military,
            sim_input(&ctx, self.economy().military.variance_percent),
        );
        battle.run(&commands);
        let outcome = battle
            .outcome()
            .cloned()
            .ok_or(MilitaryError::Corrupt("battle did not finish"))?;

        let mut tx = self.pool().begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!(
                "battle:{}:{}:{}",
                self.record().id,
                ctx.dest.q,
                ctx.dest.r
            ))
            .execute(&mut *tx)
            .await?;
        let mut players = vec![ctx.attacker, ctx.defender];
        players.sort();
        sqlx::query(
            "SELECT 1 FROM player_resources WHERE player_id = ANY($1) \
             ORDER BY player_id, resource FOR UPDATE",
        )
        .bind(&players)
        .fetch_all(&mut *tx)
        .await?;
        let closed = sqlx::query(
            "UPDATE live_battles SET status = 'finished', finished_at = $2 \
             WHERE id = $1 AND status = 'open'",
        )
        .bind(id)
        .bind(self.now())
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if closed == 0 {
            return Ok(());
        }
        self.conclude_battle(tx, ctx, outcome, commands, "live")
            .await?;
        Ok(())
    }

    /// Finish every open battle that has no running session (after a crash or
    /// restart). Returns how many were finished.
    pub async fn recover_live_battles(&self) -> Result<usize, MilitaryError> {
        let open: Vec<(Uuid,)> =
            sqlx::query_as("SELECT id FROM live_battles WHERE world_id = $1 AND status = 'open'")
                .bind(self.record().id)
                .fetch_all(self.pool())
                .await?;
        let mut done = 0;
        for (id,) in open {
            if self.session(id).is_none() {
                self.finish_live(id).await?;
                done += 1;
            }
        }
        Ok(done)
    }

    /// A live view of a player's fight, for clients that connect late.
    #[must_use]
    pub fn live_side_of(&self, player: PlayerId, id: Uuid) -> Option<Side> {
        let session = self.session(id)?;
        let session = session.lock().unwrap_or_else(PoisonError::into_inner);
        if session.ctx.attacker == player.as_uuid() {
            Some(Side::Attacker)
        } else if session.ctx.defender == player.as_uuid() {
            Some(Side::Defender)
        } else {
            None
        }
    }
}

fn sim_input(ctx: &BattleCtx, variance_percent: i64) -> SimInput {
    SimInput {
        seed: ctx.seed,
        attacker: ctx.army.troops,
        defender: ctx.defender_troops,
        militia: ctx.militia,
        terrain_defense_percent: ctx.terrain_defense_percent,
        fortification_percent: ctx.fortification_percent,
        variance_percent,
    }
}

#[allow(dead_code)]
fn _unused(_: DateTime<Utc>, _: ArmyId) {
    let _ = worldgen::contains;
}
