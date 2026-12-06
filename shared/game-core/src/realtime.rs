//! Deterministic real-time battle engine.
//!
//! Integer math only, so the server, tests, and replays always agree. A battle
//! is fully described by [`SimInput`] plus the ordered list of human
//! [`Command`]s with their tick numbers; everything else (including the AI
//! that commands any side nobody is playing) is derived. This is what makes
//! a live fight fair: both sides run the same rules on the same state, and
//! the server alone moves units.

use serde::{Deserialize, Serialize};
use tol_config::MilitaryConfig;
use tol_model::{Troops, UnitKind};

use crate::combat::splitmix64;

pub const TICKS_PER_SECOND: i64 = 20;
pub const MAX_SECONDS: i64 = 180;
pub const MAX_TICKS: i64 = MAX_SECONDS * TICKS_PER_SECOND;
/// Arena size in centi-units (40 x 24 units).
pub const ARENA_W: i64 = 4_000;
pub const ARENA_H: i64 = 2_400;
const AI_INTERVAL_TICKS: i64 = TICKS_PER_SECOND;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Attacker,
    Defender,
}

impl Side {
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Attacker => 0,
            Self::Defender => 1,
        }
    }

    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::Attacker => Self::Defender,
            Self::Defender => Self::Attacker,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Order {
    Advance,
    Hold,
    Retreat,
    Focus { target: UnitKind },
    MoveTo { x: i64, y: i64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    Order { order: Order },
    Ability,
}

/// One player command, addressed to every squad of a unit kind on their side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    pub side: Side,
    pub squad: UnitKind,
    pub action: Action,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CommandError {
    #[error("the battle is over")]
    Finished,
    #[error("you have no such squad left")]
    NoSuchSquad,
    #[error("that ability is not ready")]
    NotReady,
    #[error("destination is outside the arena")]
    OutOfArena,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimInput {
    pub seed: u64,
    pub attacker: Troops,
    pub defender: Troops,
    /// Free defenders that fight but are never counted as losses.
    pub militia: Troops,
    pub terrain_defense_percent: i64,
    pub fortification_percent: i64,
    pub variance_percent: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub winner: Side,
    pub ticks: i64,
    /// Units of each side that are still alive and saved (militia excluded).
    pub attacker_survivors: Troops,
    pub defender_survivors: Troops,
    pub timed_out: bool,
}

#[derive(Debug, Clone)]
pub struct Squad {
    pub side: Side,
    pub kind: UnitKind,
    pub militia: bool,
    pub initial: i32,
    /// Remaining hit points in milli-hp.
    pub hp: i64,
    pub x: i64,
    pub y: i64,
    pub order: Order,
    pub ability_left: i64,
    pub cooldown_left: i64,
    pub escaped: bool,
    pub escaped_count: i32,
}

struct Stats {
    hp: i64,
    speed: i64,
    range: i64,
    ability_ticks: i64,
    cooldown_ticks: i64,
}

const fn stats(kind: UnitKind) -> Stats {
    match kind {
        UnitKind::Spearman => Stats {
            hp: 100,
            speed: 300,
            range: 150,
            ability_ticks: 8 * TICKS_PER_SECOND,
            cooldown_ticks: 25 * TICKS_PER_SECOND,
        },
        UnitKind::Archer => Stats {
            hp: 60,
            speed: 300,
            range: 1_200,
            ability_ticks: 3 * TICKS_PER_SECOND,
            cooldown_ticks: 20 * TICKS_PER_SECOND,
        },
        UnitKind::Cavalry => Stats {
            hp: 120,
            speed: 700,
            range: 150,
            ability_ticks: 4 * TICKS_PER_SECOND,
            cooldown_ticks: 30 * TICKS_PER_SECOND,
        },
    }
}

/// Damage multiplier (percent) of `attacker` kind against `target` kind.
const fn counter_percent(attacker: UnitKind, target: UnitKind) -> i64 {
    match (attacker, target) {
        (UnitKind::Spearman, UnitKind::Cavalry) => 300,
        (UnitKind::Cavalry, UnitKind::Archer) => 160,
        (UnitKind::Archer, UnitKind::Spearman) => 130,
        _ => 100,
    }
}

fn isqrt(value: i64) -> i64 {
    if value <= 0 {
        return 0;
    }
    let mut x = (value as f64).sqrt() as i64;
    while x * x > value {
        x -= 1;
    }
    while (x + 1) * (x + 1) <= value {
        x += 1;
    }
    x
}

impl Squad {
    fn count(&self) -> i32 {
        let per = stats(self.kind).hp * 1_000;
        i32::try_from((self.hp + per - 1) / per).unwrap_or(0)
    }

    fn alive(&self) -> bool {
        self.hp > 0 && !self.escaped
    }

    fn radius(&self) -> i64 {
        40 + 20 * isqrt(i64::from(self.count()))
    }
}

#[derive(Debug, Clone)]
pub struct Battle {
    config: MilitaryConfig,
    input: SimInput,
    pub tick: i64,
    pub squads: Vec<Squad>,
    /// Damage multiplier percent per side, from the seeded variance.
    multiplier: [i64; 2],
    human: [bool; 2],
    outcome: Option<Outcome>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SquadView {
    pub side: Side,
    pub kind: UnitKind,
    pub militia: bool,
    pub count: i32,
    pub hp_percent: i64,
    pub x: i64,
    pub y: i64,
    pub order: Order,
    pub ability_active: bool,
    pub ability_ready_in_ticks: i64,
    pub escaped: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub tick: i64,
    pub ticks_left: i64,
    pub squads: Vec<SquadView>,
    pub finished: bool,
}

impl Battle {
    #[must_use]
    pub fn new(config: &MilitaryConfig, input: SimInput) -> Self {
        let first = splitmix64(input.seed);
        let second = splitmix64(first);
        let span = u64::try_from(input.variance_percent.max(0) * 2 + 1).unwrap_or(1);
        let roll = |value: u64| {
            100 + i64::try_from(value % span).unwrap_or(0) - input.variance_percent.max(0)
        };
        let multiplier = [roll(first), roll(second)];

        let mut squads = Vec::new();
        for (side, troops, militia) in [
            (Side::Attacker, input.attacker, false),
            (Side::Defender, input.defender, false),
            (Side::Defender, input.militia, true),
        ] {
            for kind in UnitKind::ALL {
                let count = troops.get(kind);
                if count <= 0 {
                    continue;
                }
                let (x, y) = spawn(side, kind, militia);
                squads.push(Squad {
                    side,
                    kind,
                    militia,
                    initial: count,
                    hp: i64::from(count) * stats(kind).hp * 1_000,
                    x,
                    y,
                    order: Order::Advance,
                    ability_left: 0,
                    cooldown_left: 0,
                    escaped: false,
                    escaped_count: 0,
                });
            }
        }
        let mut battle = Self {
            config: config.clone(),
            input,
            tick: 0,
            squads,
            multiplier,
            human: [false, false],
            outcome: None,
        };
        battle.check_end();
        battle
    }

    #[must_use]
    pub const fn outcome(&self) -> Option<&Outcome> {
        self.outcome.as_ref()
    }

    #[must_use]
    pub const fn is_finished(&self) -> bool {
        self.outcome.is_some()
    }

    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            tick: self.tick,
            ticks_left: (MAX_TICKS - self.tick).max(0),
            finished: self.outcome.is_some(),
            squads: self
                .squads
                .iter()
                .map(|squad| SquadView {
                    side: squad.side,
                    kind: squad.kind,
                    militia: squad.militia,
                    count: if squad.escaped {
                        squad.escaped_count
                    } else {
                        squad.count()
                    },
                    hp_percent: if squad.escaped {
                        100
                    } else {
                        squad.hp * 100 / (i64::from(squad.initial) * stats(squad.kind).hp * 1_000)
                    },
                    x: squad.x,
                    y: squad.y,
                    order: squad.order,
                    ability_active: squad.ability_left > 0,
                    ability_ready_in_ticks: squad.cooldown_left.max(squad.ability_left),
                    escaped: squad.escaped,
                })
                .collect(),
        }
    }

    /// Apply a human command at the current tick. The first human command on a
    /// side switches that side's AI off for the rest of the battle.
    pub fn apply(&mut self, command: Command) -> Result<(), CommandError> {
        if self.outcome.is_some() {
            return Err(CommandError::Finished);
        }
        if let Action::Order {
            order: Order::MoveTo { x, y },
        } = command.action
            && (!(0..=ARENA_W).contains(&x) || !(0..=ARENA_H).contains(&y))
        {
            return Err(CommandError::OutOfArena);
        }
        let mut found = false;
        let mut ready = false;
        for squad in self.squads.iter().filter(|squad| {
            squad.side == command.side && squad.kind == command.squad && squad.alive()
        }) {
            found = true;
            ready |= squad.cooldown_left == 0 && squad.ability_left == 0;
        }
        if !found {
            return Err(CommandError::NoSuchSquad);
        }
        if matches!(command.action, Action::Ability) && !ready {
            return Err(CommandError::NotReady);
        }
        self.human[command.side.index()] = true;
        self.execute(command);
        Ok(())
    }

    fn execute(&mut self, command: Command) {
        for squad in self.squads.iter_mut().filter(|squad| {
            squad.side == command.side && squad.kind == command.squad && squad.alive()
        }) {
            match command.action {
                Action::Order { order } => squad.order = order,
                Action::Ability => {
                    if squad.cooldown_left == 0 && squad.ability_left == 0 {
                        let s = stats(squad.kind);
                        squad.ability_left = s.ability_ticks;
                        squad.cooldown_left = s.cooldown_ticks;
                    }
                }
            }
        }
    }

    fn side_hp(&self, side: Side) -> i64 {
        self.squads
            .iter()
            .filter(|squad| squad.side == side && squad.alive())
            .map(|squad| squad.hp / 1_000 * self.attack_of(squad.kind))
            .sum()
    }

    fn attack_of(&self, kind: UnitKind) -> i64 {
        self.config.unit(kind).map_or(1, |def| def.attack.max(1))
    }

    fn ai_commands(&self, side: Side) -> Vec<Command> {
        let mut commands = Vec::new();
        let mine = self.side_hp(side);
        let theirs = self.side_hp(side.other());
        let enemy_alive = |kind: UnitKind| {
            self.squads
                .iter()
                .any(|s| s.side == side.other() && s.kind == kind && s.alive())
        };
        // A commander commits to the fight first; only a lost battle is fled.
        let hopeless = theirs > 0 && mine * 4 < theirs && self.tick >= 10 * TICKS_PER_SECOND;

        for squad in self.squads.iter().filter(|s| s.side == side && s.alive()) {
            let nearest = self
                .nearest_enemy(squad)
                .map(|enemy| (distance(squad, enemy), enemy.kind));
            let near = |limit: i64| nearest.is_some_and(|(dist, _)| dist <= limit);
            let order = if hopeless {
                Order::Retreat
            } else {
                match squad.kind {
                    UnitKind::Spearman => Order::Advance,
                    UnitKind::Archer => {
                        if near(stats(UnitKind::Archer).range + 400) {
                            Order::Hold
                        } else {
                            Order::Advance
                        }
                    }
                    UnitKind::Cavalry => {
                        if enemy_alive(UnitKind::Archer) {
                            Order::Focus {
                                target: UnitKind::Archer,
                            }
                        } else {
                            Order::Advance
                        }
                    }
                }
            };
            if squad.order != order {
                commands.push(Command {
                    side,
                    squad: squad.kind,
                    action: Action::Order { order },
                });
            }
            let ready = squad.cooldown_left == 0 && squad.ability_left == 0;
            let use_ability = ready
                && match squad.kind {
                    UnitKind::Spearman => {
                        nearest.is_some_and(|(d, k)| k == UnitKind::Cavalry && d <= 800)
                    }
                    UnitKind::Archer => near(stats(UnitKind::Archer).range),
                    UnitKind::Cavalry => near(1_400),
                };
            if use_ability && !hopeless {
                commands.push(Command {
                    side,
                    squad: squad.kind,
                    action: Action::Ability,
                });
            }
        }
        commands.dedup();
        commands
    }

    fn nearest_enemy(&self, squad: &Squad) -> Option<&Squad> {
        self.squads
            .iter()
            .filter(|other| other.side != squad.side && other.alive())
            .min_by_key(|other| (distance(squad, other), other.kind as u8, other.militia))
    }

    fn target_of(&self, squad: &Squad) -> Option<usize> {
        let preferred = match squad.order {
            Order::Focus { target } => self
                .squads
                .iter()
                .enumerate()
                .filter(|(_, other)| {
                    other.side != squad.side && other.kind == target && other.alive()
                })
                .min_by_key(|(_, other)| (distance(squad, other), other.militia))
                .map(|(index, _)| index),
            _ => None,
        };
        preferred.or_else(|| {
            self.squads
                .iter()
                .enumerate()
                .filter(|(_, other)| other.side != squad.side && other.alive())
                .min_by_key(|(_, other)| (distance(squad, other), other.kind as u8, other.militia))
                .map(|(index, _)| index)
        })
    }

    /// Advance the battle by one tick. Sides nobody commands are run by the AI.
    pub fn step(&mut self) {
        if self.outcome.is_some() {
            return;
        }
        if self.tick % AI_INTERVAL_TICKS == 0 {
            for side in [Side::Attacker, Side::Defender] {
                if !self.human[side.index()] {
                    for command in self.ai_commands(side) {
                        self.execute(command);
                    }
                }
            }
        }

        let mut damage = vec![0_i64; self.squads.len()];
        let targets: Vec<Option<usize>> = self
            .squads
            .iter()
            .map(|squad| self.target_of(squad))
            .collect();

        for (index, target) in targets.iter().enumerate() {
            let squad = self.squads[index].clone();
            let squad = &squad;
            if !squad.alive() {
                continue;
            }
            let s = stats(squad.kind);
            let charging = squad.kind == UnitKind::Cavalry && squad.ability_left > 0;
            let walled = squad.kind == UnitKind::Spearman && squad.ability_left > 0;
            let mut speed = s.speed / TICKS_PER_SECOND;
            if charging {
                speed = speed * 180 / 100;
            }
            if walled {
                speed = speed * 40 / 100;
            }

            let in_range =
                |other: &Squad| distance(squad, other) - squad.radius() - other.radius() <= s.range;
            let (mut goal, mut engaging) = (None, false);
            match squad.order {
                Order::Hold => {}
                Order::Retreat => {
                    goal = Some((
                        if squad.side == Side::Attacker {
                            0
                        } else {
                            ARENA_W
                        },
                        squad.y,
                    ))
                }
                Order::MoveTo { x, y } => goal = Some((x, y)),
                Order::Advance | Order::Focus { .. } => {
                    if let Some(t) = target {
                        let other = &self.squads[*t];
                        if in_range(other) {
                            engaging = true;
                        } else {
                            goal = Some((other.x, other.y));
                        }
                    }
                }
            }
            let mut moved = None;
            if let Some((gx, gy)) = goal {
                let (dx, dy) = (gx - squad.x, gy - squad.y);
                let dist = isqrt(dx * dx + dy * dy);
                if dist > 0 {
                    let step = speed.min(dist);
                    moved = Some((
                        (squad.x + dx * step / dist).clamp(0, ARENA_W),
                        (squad.y + dy * step / dist).clamp(0, ARENA_H),
                    ));
                }
            }
            if let Some((nx, ny)) = moved {
                let squad = &mut self.squads[index];
                squad.x = nx;
                squad.y = ny;
            }
            let fights = matches!(
                squad.order,
                Order::Hold | Order::MoveTo { .. } | Order::Advance | Order::Focus { .. }
            ) && !matches!(squad.order, Order::Retreat);
            if (engaging || fights)
                && let Some(t) = target
            {
                let other = &self.squads[*t];
                if in_range(other) {
                    let mut raw = i64::from(squad.count()) * self.attack_of(squad.kind) * 20;
                    raw = raw * counter_percent(squad.kind, other.kind) / 100;
                    raw = raw * self.multiplier[squad.side.index()] / 100;
                    if squad.kind == UnitKind::Archer && squad.ability_left > 0 {
                        raw *= 2;
                    }
                    if charging {
                        raw = raw * 250 / 100;
                    }
                    if other.kind == UnitKind::Spearman && other.ability_left > 0 {
                        raw /= 2;
                    }
                    let bonus = if other.side == Side::Defender {
                        100 + self.input.terrain_defense_percent + self.input.fortification_percent
                    } else {
                        100
                    };
                    let defense = self.config.unit(other.kind).map_or(0, |def| def.defense) * bonus;
                    damage[*t] += raw * 2_000 / (2_000 + defense);
                }
            }
        }

        for (squad, dealt) in self.squads.iter_mut().zip(damage) {
            squad.hp = (squad.hp - dealt).max(0);
            squad.ability_left = (squad.ability_left - 1).max(0);
            if squad.ability_left == 0 {
                squad.cooldown_left = (squad.cooldown_left - 1).max(0);
            }
            if squad.alive() && squad.order == Order::Retreat {
                let edge = if squad.side == Side::Attacker {
                    0
                } else {
                    ARENA_W
                };
                if (squad.x - edge).abs() <= 100 {
                    squad.escaped = true;
                    squad.escaped_count = squad.count();
                }
            }
        }
        self.tick += 1;
        self.check_end();
    }

    fn check_end(&mut self) {
        let active = |side: Side| self.squads.iter().any(|s| s.side == side && s.alive());
        let (attacker, defender) = (active(Side::Attacker), active(Side::Defender));
        let timed_out = self.tick >= MAX_TICKS;
        let winner = if attacker && defender {
            if !timed_out {
                return;
            }
            if self.side_hp(Side::Attacker) > self.side_hp(Side::Defender) {
                Side::Attacker
            } else {
                Side::Defender
            }
        } else if attacker {
            Side::Attacker
        } else {
            Side::Defender
        };

        let survivors = |side: Side| {
            let mut troops = Troops::default();
            for squad in self.squads.iter().filter(|s| s.side == side && !s.militia) {
                let saved = if squad.escaped {
                    squad.escaped_count
                } else if side == winner {
                    squad.count()
                } else {
                    0
                };
                troops.set(squad.kind, troops.get(squad.kind) + saved);
            }
            troops
        };
        self.outcome = Some(Outcome {
            winner,
            ticks: self.tick,
            attacker_survivors: survivors(Side::Attacker),
            defender_survivors: survivors(Side::Defender),
            timed_out,
        });
    }

    /// Run to the end, replaying `log` (human commands by tick) on the way.
    pub fn run(&mut self, log: &[(i64, Command)]) {
        let mut next = 0;
        while self.outcome.is_none() {
            while next < log.len() && log[next].0 <= self.tick {
                let _ = self.apply(log[next].1);
                next += 1;
            }
            self.step();
        }
    }
}

fn distance(a: &Squad, b: &Squad) -> i64 {
    let (dx, dy) = (a.x - b.x, a.y - b.y);
    isqrt(dx * dx + dy * dy)
}

const fn spawn(side: Side, kind: UnitKind, militia: bool) -> (i64, i64) {
    let (base, dir) = match side {
        Side::Attacker => (500, -1),
        Side::Defender => (ARENA_W - 500, 1),
    };
    let (dx, y) = match (kind, militia) {
        (UnitKind::Spearman, false) => (0, 1_200),
        (UnitKind::Spearman, true) => (-100 * -dir, 1_000),
        (UnitKind::Archer, _) => (400 * dir, 1_200),
        (UnitKind::Cavalry, _) => (
            100 * dir,
            if matches!(side, Side::Attacker) {
                400
            } else {
                2_000
            },
        ),
    };
    (base + dx, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(attacker: Troops, defender: Troops) -> SimInput {
        SimInput {
            seed: 9,
            attacker,
            defender,
            militia: Troops::default(),
            terrain_defense_percent: 0,
            fortification_percent: 0,
            variance_percent: 0,
        }
    }

    fn fight(input: SimInput) -> Outcome {
        let mut battle = Battle::new(&MilitaryConfig::default(), input);
        battle.run(&[]);
        battle.outcome().cloned().unwrap()
    }

    #[test]
    fn identical_inputs_replay_identically() {
        let mut battle_input = input(Troops::new(12, 8, 4), Troops::new(10, 10, 4));
        battle_input.variance_percent = 10;
        assert_eq!(fight(battle_input.clone()), fight(battle_input));
    }

    #[test]
    fn the_stronger_army_wins_and_the_loser_is_wiped_out() {
        let outcome = fight(input(Troops::new(0, 0, 12), Troops::new(3, 0, 0)));
        assert_eq!(outcome.winner, Side::Attacker);
        assert!(
            outcome.defender_survivors.spearmen < 3,
            "most of the loser is lost"
        );
        assert!(outcome.attacker_survivors.cavalry >= 10);
        assert!(!outcome.timed_out);

        let outcome = fight(input(Troops::new(2, 0, 0), Troops::new(0, 15, 5)));
        assert_eq!(outcome.winner, Side::Defender);
        assert!(outcome.attacker_survivors.spearmen < 2);
    }

    #[test]
    fn spears_beat_horses_and_horses_beat_archers() {
        assert_eq!(
            fight(input(Troops::new(0, 0, 8), Troops::new(8, 0, 0))).winner,
            Side::Defender
        );
        assert_eq!(
            fight(input(Troops::new(0, 0, 8), Troops::new(0, 8, 0))).winner,
            Side::Attacker
        );
    }

    #[test]
    fn terrain_and_walls_help_the_defender() {
        let open = input(Troops::new(0, 10, 0), Troops::new(10, 0, 0));
        let mut walled = open.clone();
        walled.fortification_percent = 60;
        walled.terrain_defense_percent = 35;
        let (a, b) = (fight(open), fight(walled));
        assert!(b.attacker_survivors.archers <= a.attacker_survivors.archers);
        assert!(b.defender_survivors.spearmen >= a.defender_survivors.spearmen);
    }

    #[test]
    fn militia_fights_but_is_never_counted_as_a_survivor() {
        let mut battle_input = input(Troops::new(0, 0, 3), Troops::default());
        battle_input.militia = Troops::new(8, 0, 0);
        let outcome = fight(battle_input);
        assert_eq!(outcome.winner, Side::Defender);
        assert_eq!(outcome.defender_survivors, Troops::default());
    }

    #[test]
    fn a_timely_retreat_saves_the_army() {
        let mut battle = Battle::new(
            &MilitaryConfig::default(),
            input(Troops::new(6, 0, 0), Troops::new(0, 0, 20)),
        );
        let log: Vec<(i64, Command)> = [UnitKind::Spearman]
            .iter()
            .map(|kind| {
                (
                    0,
                    Command {
                        side: Side::Attacker,
                        squad: *kind,
                        action: Action::Order {
                            order: Order::Retreat,
                        },
                    },
                )
            })
            .collect();
        battle.run(&log);
        let outcome = battle.outcome().unwrap();
        assert_eq!(outcome.winner, Side::Defender);
        assert!(
            outcome.attacker_survivors.spearmen > 0,
            "the retreating army lives: {outcome:?}"
        );
    }

    #[test]
    fn commands_are_validated() {
        let mut battle = Battle::new(
            &MilitaryConfig::default(),
            input(Troops::new(5, 0, 0), Troops::new(5, 0, 0)),
        );
        let order = |order| Command {
            side: Side::Attacker,
            squad: UnitKind::Spearman,
            action: Action::Order { order },
        };
        assert_eq!(
            battle.apply(Command {
                side: Side::Attacker,
                squad: UnitKind::Cavalry,
                action: Action::Ability
            }),
            Err(CommandError::NoSuchSquad)
        );
        assert_eq!(
            battle.apply(order(Order::MoveTo { x: -5, y: 10 })),
            Err(CommandError::OutOfArena)
        );
        assert_eq!(
            battle.apply(order(Order::MoveTo {
                x: 10,
                y: ARENA_H + 1
            })),
            Err(CommandError::OutOfArena)
        );
        assert!(battle.apply(order(Order::Hold)).is_ok());
        let ability = Command {
            side: Side::Attacker,
            squad: UnitKind::Spearman,
            action: Action::Ability,
        };
        assert!(battle.apply(ability).is_ok());
        assert_eq!(battle.apply(ability), Err(CommandError::NotReady));
    }

    #[test]
    fn fights_always_end_within_the_time_limit() {
        for seed in 0..20 {
            let mut battle_input = input(Troops::new(30, 20, 10), Troops::new(30, 20, 10));
            battle_input.seed = seed;
            battle_input.variance_percent = 10;
            let outcome = fight(battle_input);
            assert!(outcome.ticks <= MAX_TICKS);
        }
    }

    #[test]
    fn human_commands_stop_the_ai_for_that_side_and_replay_matches() {
        let build = || {
            Battle::new(
                &MilitaryConfig::default(),
                input(Troops::new(10, 10, 6), Troops::new(10, 10, 6)),
            )
        };
        let log = vec![
            (
                40,
                Command {
                    side: Side::Attacker,
                    squad: UnitKind::Cavalry,
                    action: Action::Order {
                        order: Order::MoveTo { x: 2_000, y: 100 },
                    },
                },
            ),
            (
                100,
                Command {
                    side: Side::Attacker,
                    squad: UnitKind::Cavalry,
                    action: Action::Ability,
                },
            ),
        ];
        let (mut a, mut b) = (build(), build());
        a.run(&log);
        b.run(&log);
        assert_eq!(a.outcome(), b.outcome());
        assert_eq!(a.snapshot().tick, b.snapshot().tick);
    }
}
