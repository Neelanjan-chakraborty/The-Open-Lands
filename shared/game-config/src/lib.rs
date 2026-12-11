//! Shared, serializable game configuration.
//!
//! Balance values live here so the client and server can agree on costs,
//! durations, and starting state without duplicating magic numbers. The server
//! remains authoritative even when the client uses the same configuration.

pub mod achievements;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tol_model::{BuildingKind, ResourceInventory, ResourceKind, ResourceStock, UnitKind};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldConfig {
    /// Deterministic world seed. The same seed always produces the same terrain.
    pub seed: i64,
    /// Map width in odd-r offset columns.
    pub width: i32,
    /// Map height in odd-r offset rows.
    pub height: i32,
    /// Number of axial tiles per chunk edge.
    pub chunk_size: i32,
}

impl Default for WorldConfig {
    fn default() -> Self {
        Self {
            seed: 42,
            width: 256,
            height: 256,
            chunk_size: 16,
        }
    }
}

impl WorldConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.width < 16 || self.width > 4096 {
            return Err(ConfigError::InvalidWorld(
                "width must be between 16 and 4096".to_string(),
            ));
        }
        if self.height < 16 || self.height > 4096 {
            return Err(ConfigError::InvalidWorld(
                "height must be between 16 and 4096".to_string(),
            ));
        }
        if self.chunk_size < 4 || self.chunk_size > 64 {
            return Err(ConfigError::InvalidWorld(
                "chunk_size must be between 4 and 64".to_string(),
            ));
        }
        Ok(())
    }

    #[must_use]
    pub fn chunks_x(&self) -> i32 {
        (self.width + self.chunk_size - 1) / self.chunk_size
    }

    #[must_use]
    pub fn chunks_y(&self) -> i32 {
        (self.height + self.chunk_size - 1) / self.chunk_size
    }

    /// Inclusive chunk-column range covering the odd-r offset world.
    ///
    /// The origin offset cell maps to axial `(0, 0)`, so western rows extend
    /// into negative `q` and therefore negative chunk indices.
    #[must_use]
    pub fn chunk_x_bounds(&self) -> (i32, i32) {
        let min_q = -((self.height - 1) / 2);
        let max_q = self.width - 1;
        (
            min_q.div_euclid(self.chunk_size),
            max_q.div_euclid(self.chunk_size),
        )
    }

    /// Inclusive chunk-row range covering the odd-r offset world.
    #[must_use]
    pub fn chunk_y_bounds(&self) -> (i32, i32) {
        (0, (self.height - 1).div_euclid(self.chunk_size))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProtectionConfig {
    pub beginner_hours: i64,
    pub max_hours: i64,
}

impl Default for ProtectionConfig {
    fn default() -> Self {
        Self {
            beginner_hours: 72,
            max_hours: 7 * 24,
        }
    }
}

impl ProtectionConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.beginner_hours <= 0 {
            return Err(ConfigError::InvalidProtection(
                "beginner_hours must be positive".to_string(),
            ));
        }
        if self.max_hours < self.beginner_hours {
            return Err(ConfigError::InvalidProtection(
                "max_hours must be >= beginner_hours".to_string(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ResourceCost {
    pub food: i64,
    pub wood: i64,
    pub stone: i64,
    pub gold: i64,
}

impl ResourceCost {
    #[must_use]
    pub const fn get(&self, kind: ResourceKind) -> i64 {
        match kind {
            ResourceKind::Food => self.food,
            ResourceKind::Wood => self.wood,
            ResourceKind::Stone => self.stone,
            ResourceKind::Gold => self.gold,
        }
    }

    #[must_use]
    pub fn scaled(&self, numerator: i64, denominator: i64) -> Self {
        let scale = |value: i64| value * numerator / denominator;
        Self {
            food: scale(self.food),
            wood: scale(self.wood),
            stone: scale(self.stone),
            gold: scale(self.gold),
        }
    }
}

/// Stats for one level of a building. `produces` is units per hour at 100%
/// happiness; storage and housing apply to the whole settlement.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildingLevelDef {
    pub cost: ResourceCost,
    pub build_seconds: i64,
    pub workers: i64,
    pub produces: Option<(ResourceKind, i64)>,
    pub storage_bonus: i64,
    pub housing: i64,
    /// Gold per hour it costs to keep this building manned.
    #[serde(default)]
    pub upkeep_gold: i64,
    /// Units per hour per point of tile richness (extractors only).
    #[serde(default)]
    pub extract_per_richness: i64,
    /// Defensive bonus on its tile, in percent of defence.
    #[serde(default)]
    pub fortification_percent: i64,
    /// Free defenders stationed with it.
    #[serde(default)]
    pub militia: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildingDef {
    pub kind: BuildingKind,
    /// Index 0 is level 1; the cost of a level is the cost to reach it.
    pub levels: Vec<BuildingLevelDef>,
}

impl BuildingDef {
    #[must_use]
    pub fn max_level(&self) -> i32 {
        i32::try_from(self.levels.len()).unwrap_or(i32::MAX)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettlementLevelDef {
    /// Cost and duration to reach this level (zero for level 1).
    pub cost: ResourceCost,
    pub build_seconds: i64,
    pub population_base: i64,
    pub storage_bonus: i64,
    pub supply_bonus: i32,
    /// Completed buildings required before upgrading *to* this level.
    pub required_buildings: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnitDef {
    pub kind: UnitKind,
    pub attack: i64,
    pub defense: i64,
    /// Percent of base marching speed (100 = baseline).
    pub speed_percent: i64,
    pub cost: ResourceCost,
    /// Army supply consumed per unit.
    pub supply: i64,
    pub upkeep_food_per_hour: i64,
    /// Training time per unit in a level 1 building (a batch takes `batch_size` times this).
    #[serde(default = "default_train_seconds_per_unit")]
    pub train_seconds_per_unit: i64,
}

fn default_train_seconds_per_unit() -> i64 {
    12
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MilitaryConfig {
    pub units: Vec<UnitDef>,
    pub base_supply_cap: i64,
    pub supply_per_settlement_level: i64,
    pub max_recruit_per_order: i32,
    pub recruit_cooldown_seconds: i64,
    pub max_move_distance: i32,
    pub seconds_per_tile: i64,
    pub battle_cooldown_seconds: i64,
    /// Free defenders per settlement level on a settlement tile.
    pub militia_per_level: i32,
    pub settlement_fortification_percent: i64,
    pub fortification_per_level_percent: i64,
    pub plunder_percent: i64,
    /// Each side's strength varies by up to this many percent, seeded.
    pub variance_percent: i64,
    /// Winning attacks needed to make a settlement fall.
    pub siege_breaches_to_fall: i32,
    /// Breaches are forgotten after this long without a new one.
    pub siege_decay_seconds: i64,
    /// While food is gone, a share of every army deserts this often.
    pub desertion_interval_seconds: i64,
    pub desertion_percent: i64,
    /// Allied armies may add at most this much army supply to one defence.
    pub joint_defence_supply_cap: i64,
    pub sight_settlement: i32,
    pub sight_army: i32,
    pub sight_tile: i32,
    /// Troops in one training batch; a batch is one slot in the training queue.
    pub batch_size: i32,
    /// Batches the central training queue holds at settlement level 1.
    pub max_training_batches: i32,
    /// Extra queue slots per settlement level above 1.
    pub training_batches_per_level: i32,
    /// Each building level above 1 trains this many percent faster (capped at 75).
    pub training_level_speedup_percent: i64,
}

impl Default for MilitaryConfig {
    fn default() -> Self {
        let cost = |food, wood, stone, gold| ResourceCost {
            food,
            wood,
            stone,
            gold,
        };
        Self {
            units: vec![
                UnitDef {
                    kind: UnitKind::Spearman,
                    attack: 6,
                    defense: 10,
                    speed_percent: 100,
                    cost: cost(10, 10, 0, 15),
                    supply: 1,
                    upkeep_food_per_hour: 1,
                    train_seconds_per_unit: 12,
                },
                UnitDef {
                    kind: UnitKind::Archer,
                    attack: 10,
                    defense: 5,
                    speed_percent: 100,
                    cost: cost(10, 20, 0, 25),
                    supply: 1,
                    upkeep_food_per_hour: 1,
                    train_seconds_per_unit: 18,
                },
                UnitDef {
                    kind: UnitKind::Cavalry,
                    attack: 14,
                    defense: 8,
                    speed_percent: 200,
                    cost: cost(30, 0, 10, 60),
                    supply: 2,
                    upkeep_food_per_hour: 2,
                    train_seconds_per_unit: 30,
                },
            ],
            base_supply_cap: 12,
            supply_per_settlement_level: 8,
            max_recruit_per_order: 100,
            recruit_cooldown_seconds: 10,
            max_move_distance: 256,
            seconds_per_tile: 600,
            battle_cooldown_seconds: 600,
            militia_per_level: 4,
            settlement_fortification_percent: 50,
            fortification_per_level_percent: 10,
            plunder_percent: 20,
            variance_percent: 10,
            siege_breaches_to_fall: 3,
            siege_decay_seconds: 24 * 3_600,
            desertion_interval_seconds: 3_600,
            desertion_percent: 10,
            joint_defence_supply_cap: 20,
            sight_settlement: 16,
            sight_army: 3,
            sight_tile: 1,
            batch_size: 5,
            max_training_batches: 4,
            training_batches_per_level: 1,
            training_level_speedup_percent: 10,
        }
    }
}

impl MilitaryConfig {
    #[must_use]
    pub fn unit(&self, kind: UnitKind) -> Option<&UnitDef> {
        self.units.iter().find(|def| def.kind == kind)
    }

    /// Batches the central training queue may hold at `settlement_level`.
    #[must_use]
    pub fn training_slots(&self, settlement_level: i32) -> i64 {
        i64::from(self.max_training_batches)
            + i64::from(self.training_batches_per_level) * i64::from(settlement_level.max(1) - 1)
    }

    #[must_use]
    pub fn supply_cap(&self, settlement_level: i32) -> i64 {
        self.base_supply_cap + self.supply_per_settlement_level * i64::from(settlement_level.max(1))
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        let invalid = |message: &str| Err(ConfigError::InvalidEconomy(message.to_string()));
        for kind in UnitKind::ALL {
            let Some(def) = self.unit(kind) else {
                return invalid("every unit kind needs a definition");
            };
            if def.attack < 0
                || def.defense < 0
                || def.speed_percent <= 0
                || def.supply <= 0
                || def.upkeep_food_per_hour < 0
                || def.train_seconds_per_unit < 0
                || ResourceKind::ALL
                    .iter()
                    .any(|resource| def.cost.get(*resource) < 0)
            {
                return invalid("unit definition has invalid values");
            }
        }
        if self.max_recruit_per_order <= 0
            || self.recruit_cooldown_seconds < 0
            || self.max_move_distance <= 0
            || self.max_move_distance > 512
            || self.seconds_per_tile <= 0
            || self.battle_cooldown_seconds < 0
            || self.militia_per_level < 0
            || !(0..=100).contains(&self.plunder_percent)
            || !(0..=50).contains(&self.variance_percent)
            || self.siege_breaches_to_fall < 1
            || self.siege_decay_seconds < 0
            || self.desertion_interval_seconds <= 0
            || !(0..=100).contains(&self.desertion_percent)
            || self.joint_defence_supply_cap < 0
            || self.sight_settlement < 0
            || self.sight_army < 0
            || self.sight_tile < 0
            || self.base_supply_cap < 0
            || self.supply_per_settlement_level < 0
            || self.batch_size <= 0
            || self.batch_size > self.max_recruit_per_order
            || self.max_training_batches <= 0
            || self.training_batches_per_level < 0
            || !(0..=75).contains(&self.training_level_speedup_percent)
        {
            return invalid("military configuration has invalid values");
        }
        Ok(())
    }
}

/// Comeback help for a player whose capital fell. Everything here is applied
/// for `duration_hours` after the fall.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RefugeConfig {
    pub duration_hours: i64,
    /// Beginner-style protection on every tile the player still owns.
    pub protection_hours: i64,
    pub production_bonus_percent: i64,
    /// Cheaper construction, faster construction, and cheaper land claims.
    pub discount_percent: i64,
    /// The cart: supplies handed over when the capital falls.
    pub care_package: ResourceCost,
    /// Spearmen who join the camp (limited by army supply).
    pub volunteers: i32,
    /// How many settlement levels the camp loses (never below level 1).
    pub level_drop: i32,
}

impl Default for RefugeConfig {
    fn default() -> Self {
        Self {
            duration_hours: 7 * 24,
            protection_hours: 48,
            production_bonus_percent: 50,
            discount_percent: 50,
            care_package: ResourceCost {
                food: 150,
                wood: 150,
                stone: 100,
                gold: 100,
            },
            volunteers: 6,
            level_drop: 1,
        }
    }
}

impl RefugeConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        let costs = ResourceKind::ALL.map(|kind| self.care_package.get(kind));
        if self.duration_hours <= 0
            || self.protection_hours < 0
            || self.production_bonus_percent < 0
            || self.production_bonus_percent > 500
            || !(0..=90).contains(&self.discount_percent)
            || self.volunteers < 0
            || self.level_drop < 0
            || costs.iter().any(|value| *value < 0)
        {
            return Err(ConfigError::InvalidEconomy(
                "refuge configuration has invalid values".to_string(),
            ));
        }
        Ok(())
    }
}

/// Conquest, occupation, homeland, war and kingdom rules. All data-driven.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TerritoryConfig {
    /// Winning battles in a province needed before occupation starts.
    pub pressure_threshold: i32,
    pub pressure_decay_seconds: i64,
    /// Extra pressure needed per this many points of the defender's war exhaustion.
    pub exhaustion_per_extra_pressure: i32,
    pub max_extra_pressure: i32,
    pub occupation_hours: i64,
    pub homeland_occupation_hours: i64,
    /// Nobody can occupy a homeland again for this long after an occupation ends.
    pub homeland_shield_hours: i64,
    /// The same attacker cannot occupy the same homeland again within this window.
    pub homeland_pair_cooldown_hours: i64,
    pub homeland_production_penalty_percent: i64,
    pub intel_valid_hours: i64,
    pub restitution_hours: i64,
    pub restitution_discount_percent: i64,
    /// Output of a damaged building, in percent.
    pub damaged_output_percent: i64,
    /// Repairing a damaged building costs this share of its current level's cost.
    pub repair_cost_percent: i64,
    /// A building left damaged this long falls into ruin.
    pub ruin_after_hours: i64,
    /// Repairing a ruined building costs this share of its current level's cost.
    pub ruined_repair_cost_percent: i64,
    pub war_hours: i64,
    pub war_extended_hours: i64,
    pub war_extension_window_hours: i64,
    pub war_truce_hours: i64,
    pub max_concurrent_wars: i64,
    pub war_power_ratio_cap: i64,
    pub war_power_floor: i64,
    pub war_range: i32,
    pub exhaustion_per_province_lost: i32,
    pub exhaustion_per_battle_lost: i32,
    pub exhaustion_decay_per_hour: i32,
    pub kingdom_min_members: i64,
    pub kingdom_collapse_grace_hours: i64,
    pub kingdom_max_members: i64,
    pub invite_hours: i64,
    pub treaty_hours: i64,
    pub min_account_age_hours: i64,
    /// A single treaty may cede at most this share of the ceder's provinces.
    pub cession_max_percent: i64,
    pub cession_cooldown_hours: i64,
    pub max_tribute_percent: i64,
    /// A policy change becomes active after this many hours.
    pub policy_delay_hours: i64,
    pub max_outposts_per_player: i64,
    pub outpost_min_distance: i32,
}

impl Default for TerritoryConfig {
    fn default() -> Self {
        Self {
            pressure_threshold: 3,
            pressure_decay_seconds: 24 * 3_600,
            exhaustion_per_extra_pressure: 40,
            max_extra_pressure: 2,
            occupation_hours: 24,
            homeland_occupation_hours: 12,
            homeland_shield_hours: 12,
            homeland_pair_cooldown_hours: 48,
            homeland_production_penalty_percent: 50,
            intel_valid_hours: 24,
            restitution_hours: 72,
            restitution_discount_percent: 50,
            damaged_output_percent: 50,
            repair_cost_percent: 50,
            ruin_after_hours: 48,
            ruined_repair_cost_percent: 100,
            war_hours: 24,
            war_extended_hours: 48,
            war_extension_window_hours: 6,
            war_truce_hours: 24,
            max_concurrent_wars: 2,
            war_power_ratio_cap: 4,
            war_power_floor: 200,
            war_range: 40,
            exhaustion_per_province_lost: 30,
            exhaustion_per_battle_lost: 5,
            exhaustion_decay_per_hour: 2,
            kingdom_min_members: 2,
            kingdom_collapse_grace_hours: 24,
            kingdom_max_members: 20,
            invite_hours: 48,
            treaty_hours: 24,
            min_account_age_hours: 24,
            cession_max_percent: 34,
            cession_cooldown_hours: 24,
            max_tribute_percent: 30,
            policy_delay_hours: 1,
            max_outposts_per_player: 3,
            outpost_min_distance: 2,
        }
    }
}

impl TerritoryConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        let positive = [
            i64::from(self.pressure_threshold),
            self.pressure_decay_seconds,
            self.occupation_hours,
            self.homeland_occupation_hours,
            self.war_hours,
            self.war_extended_hours,
            self.restitution_hours,
            self.ruin_after_hours,
            self.max_concurrent_wars,
            self.war_power_ratio_cap,
            i64::from(self.war_range),
            self.kingdom_min_members,
            self.kingdom_max_members,
            i64::from(self.exhaustion_per_extra_pressure),
        ];
        let percents = [
            self.homeland_production_penalty_percent,
            self.restitution_discount_percent,
            self.damaged_output_percent,
            self.repair_cost_percent,
            self.ruined_repair_cost_percent,
            self.cession_max_percent,
            self.max_tribute_percent,
        ];
        if positive.iter().any(|value| *value <= 0)
            || percents.iter().any(|value| !(0..=100).contains(value))
            || self.war_extended_hours < self.war_hours
            || self.kingdom_max_members < self.kingdom_min_members
            || self.policy_delay_hours < 0
            || self.max_outposts_per_player < 0
            || self.outpost_min_distance < 0
            || self.homeland_shield_hours < 0
            || self.homeland_pair_cooldown_hours < 0
        {
            return Err(ConfigError::InvalidEconomy(
                "territory configuration has invalid values".to_string(),
            ));
        }
        Ok(())
    }
}

/// Chat, alliance, and leaderboard rules.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SocialConfig {
    pub chat_max_len: usize,
    pub chat_rate_messages: i64,
    pub chat_rate_window_seconds: i64,
    pub chat_banned_words: Vec<String>,
    pub report_mute_threshold: i64,
    pub mute_minutes: i64,
    pub alliance_min_term_hours: i64,
    pub alliance_max_term_hours: i64,
    pub alliance_max_tribute_per_resource: i64,
    pub alliance_proposal_hours: i64,
    pub alliance_max_per_side: i64,
    /// Share of a pact-breaker's tribute that is destroyed (the rest goes to the wronged side).
    pub alliance_break_burn_percent: i64,
    pub oathbreaker_days: i64,
    pub backstab_cooldown_hours: i64,
    pub leaderboard_window_days: i64,
    pub combat_points_per_win: i64,
    /// Scoring wins against the same opponent are capped per day.
    pub combat_daily_pair_cap: i64,
    /// A season is this many days, counted from the world's creation.
    pub season_days: i64,
}

impl Default for SocialConfig {
    fn default() -> Self {
        Self {
            chat_max_len: 280,
            chat_rate_messages: 5,
            chat_rate_window_seconds: 10,
            chat_banned_words: Vec::new(),
            report_mute_threshold: 3,
            mute_minutes: 60,
            alliance_min_term_hours: 24,
            alliance_max_term_hours: 720,
            alliance_max_tribute_per_resource: 500,
            alliance_proposal_hours: 24,
            alliance_max_per_side: 2,
            alliance_break_burn_percent: 50,
            oathbreaker_days: 7,
            backstab_cooldown_hours: 24,
            leaderboard_window_days: 7,
            combat_points_per_win: 10,
            combat_daily_pair_cap: 3,
            season_days: 90,
        }
    }
}

impl SocialConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        let positive = [
            i64::try_from(self.chat_max_len).unwrap_or(0),
            self.chat_rate_messages,
            self.chat_rate_window_seconds,
            self.report_mute_threshold,
            self.mute_minutes,
            self.alliance_min_term_hours,
            self.alliance_proposal_hours,
            self.alliance_max_per_side,
            self.alliance_max_tribute_per_resource,
            self.leaderboard_window_days,
            self.combat_daily_pair_cap,
            self.season_days,
        ];
        if positive.iter().any(|value| *value <= 0)
            || self.chat_max_len > 400
            || self.alliance_max_term_hours < self.alliance_min_term_hours
            || !(0..=100).contains(&self.alliance_break_burn_percent)
        {
            return Err(ConfigError::InvalidEconomy(
                "social configuration has invalid values".to_string(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EconomyConfig {
    pub starting_resources: ResourceInventory,
    pub base_storage_capacity: i64,
    pub starting_workers: u32,
    pub buildings: Vec<BuildingDef>,
    /// Index 0 is settlement level 1.
    pub settlement_levels: Vec<SettlementLevelDef>,
    /// Builders at settlement level 1: how many constructions can run at once.
    pub max_queue_items: usize,
    /// Extra builders for each settlement level above 1.
    #[serde(default = "default_builders_per_level")]
    pub builders_per_level: usize,
    pub cancel_refund_percent: i64,
    /// Each hour the population closes this share of the gap to its housing
    /// cap, while food production is positive.
    #[serde(default = "default_population_growth_percent")]
    pub population_growth_percent_per_hour: i64,
    /// While food has run out, this share of the population leaves each hour.
    #[serde(default = "default_starvation_population_loss_percent")]
    pub starvation_population_loss_percent_per_hour: i64,
    #[serde(default)]
    pub military: MilitaryConfig,
    #[serde(default)]
    pub refuge: RefugeConfig,
    #[serde(default)]
    pub territory: TerritoryConfig,
    #[serde(default)]
    pub social: SocialConfig,
}

fn building_levels(
    base_cost: ResourceCost,
    base_seconds: i64,
    workers: i64,
    produces: Option<(ResourceKind, i64)>,
    storage_bonus: i64,
    housing: i64,
    max_level: i64,
) -> Vec<BuildingLevelDef> {
    (1..=max_level)
        .map(|level| BuildingLevelDef {
            cost: base_cost.scaled(level, 1),
            build_seconds: base_seconds * level,
            workers,
            produces: produces.map(|(kind, rate)| (kind, rate * level)),
            storage_bonus: storage_bonus * level,
            housing: housing * level,
            upkeep_gold: 0,
            extract_per_richness: 0,
            fortification_percent: 0,
            militia: 0,
        })
        .collect()
}

impl Default for EconomyConfig {
    fn default() -> Self {
        let cost = |food, wood, stone, gold| ResourceCost {
            food,
            wood,
            stone,
            gold,
        };
        let buildings = vec![
            BuildingDef {
                kind: BuildingKind::Farm,
                levels: building_levels(
                    cost(0, 60, 20, 0),
                    120,
                    2,
                    Some((ResourceKind::Food, 40)),
                    0,
                    0,
                    3,
                ),
            },
            BuildingDef {
                kind: BuildingKind::Lumberyard,
                levels: building_levels(
                    cost(20, 40, 20, 0),
                    120,
                    2,
                    Some((ResourceKind::Wood, 40)),
                    0,
                    0,
                    3,
                ),
            },
            BuildingDef {
                kind: BuildingKind::Quarry,
                levels: building_levels(
                    cost(20, 60, 0, 0),
                    180,
                    2,
                    Some((ResourceKind::Stone, 25)),
                    0,
                    0,
                    3,
                ),
            },
            BuildingDef {
                kind: BuildingKind::Market,
                levels: building_levels(
                    cost(0, 80, 60, 40),
                    240,
                    2,
                    Some((ResourceKind::Gold, 20)),
                    0,
                    0,
                    3,
                ),
            },
            BuildingDef {
                kind: BuildingKind::House,
                levels: building_levels(cost(0, 50, 20, 0), 90, 0, None, 0, 4, 3),
            },
            BuildingDef {
                kind: BuildingKind::Storehouse,
                levels: building_levels(cost(0, 80, 40, 0), 150, 1, None, 500, 0, 3),
            },
            BuildingDef {
                kind: BuildingKind::Outpost,
                levels: building_levels(cost(0, 100, 60, 40), 300, 1, None, 0, 0, 3)
                    .into_iter()
                    .zip(1_i64..)
                    .map(|(mut level, step)| {
                        level.upkeep_gold = 2 * step;
                        level.extract_per_richness = 4 * step;
                        level.fortification_percent = 25 * step;
                        level.militia = i32::try_from(2 * step).unwrap_or(2);
                        level
                    })
                    .collect(),
            },
            BuildingDef {
                kind: BuildingKind::Barracks,
                levels: building_levels(cost(0, 120, 80, 40), 240, 2, None, 0, 0, 3),
            },
            BuildingDef {
                kind: BuildingKind::ArcheryRange,
                levels: building_levels(cost(0, 140, 60, 60), 270, 2, None, 0, 0, 3),
            },
            BuildingDef {
                kind: BuildingKind::Stable,
                levels: building_levels(cost(40, 160, 80, 100), 330, 2, None, 0, 0, 3),
            },
        ];
        let settlement_levels = (1_i64..=5)
            .map(|level| {
                let step = level - 1;
                SettlementLevelDef {
                    cost: cost(0, 200 * step, 150 * step, 100 * step),
                    build_seconds: 300 * step,
                    population_base: 6 + 4 * step,
                    storage_bonus: 500 * step,
                    supply_bonus: i32::try_from(step / 2).unwrap_or(0),
                    required_buildings: usize::try_from(2 * step).unwrap_or(0),
                }
            })
            .collect();

        Self {
            starting_resources: ResourceInventory {
                food: ResourceStock::new(250, 1_000, 0),
                wood: ResourceStock::new(250, 1_000, 0),
                stone: ResourceStock::new(120, 1_000, 0),
                gold: ResourceStock::new(250, 1_000, 0),
            },
            base_storage_capacity: 1_000,
            starting_workers: 1,
            buildings,
            settlement_levels,
            max_queue_items: 2,
            builders_per_level: default_builders_per_level(),
            cancel_refund_percent: 50,
            population_growth_percent_per_hour: default_population_growth_percent(),
            starvation_population_loss_percent_per_hour:
                default_starvation_population_loss_percent(),
            military: MilitaryConfig::default(),
            refuge: RefugeConfig::default(),
            territory: TerritoryConfig::default(),
            social: SocialConfig::default(),
        }
    }
}

const fn default_builders_per_level() -> usize {
    1
}

const fn default_population_growth_percent() -> i64 {
    20
}

const fn default_starvation_population_loss_percent() -> i64 {
    5
}

impl EconomyConfig {
    /// Builders the Town Hall provides at this settlement level (settlement level 1 = `max_queue_items`).
    #[must_use]
    pub fn builders(&self, settlement_level: i32) -> usize {
        let extra = usize::try_from(settlement_level.saturating_sub(1)).unwrap_or(0);
        self.max_queue_items + extra * self.builders_per_level
    }

    /// Parse and validate an economy configuration from JSON.
    pub fn from_json(text: &str) -> Result<Self, ConfigError> {
        let config: Self = serde_json::from_str(text)
            .map_err(|error| ConfigError::InvalidEconomy(format!("invalid JSON: {error}")))?;
        config.validate()?;
        Ok(config)
    }

    /// Load from the JSON file named by `ECONOMY_CONFIG_PATH`, or use the
    /// built-in defaults when the variable is unset or empty.
    pub fn from_env() -> Result<Self, ConfigError> {
        match std::env::var("ECONOMY_CONFIG_PATH") {
            Ok(path) if !path.trim().is_empty() => {
                let text = std::fs::read_to_string(path.trim()).map_err(|error| {
                    ConfigError::InvalidEconomy(format!("cannot read {path}: {error}"))
                })?;
                Self::from_json(&text)
            }
            _ => {
                let config = Self::default();
                config.validate()?;
                Ok(config)
            }
        }
    }

    #[must_use]
    pub fn building(&self, kind: BuildingKind) -> Option<&BuildingDef> {
        self.buildings.iter().find(|def| def.kind == kind)
    }

    #[must_use]
    pub fn building_level(&self, kind: BuildingKind, level: i32) -> Option<&BuildingLevelDef> {
        let index = usize::try_from(level.checked_sub(1)?).ok()?;
        self.building(kind)?.levels.get(index)
    }

    #[must_use]
    pub fn settlement_level(&self, level: i32) -> Option<&SettlementLevelDef> {
        let index = usize::try_from(level.checked_sub(1)?).ok()?;
        self.settlement_levels.get(index)
    }

    #[must_use]
    pub fn max_settlement_level(&self) -> i32 {
        i32::try_from(self.settlement_levels.len()).unwrap_or(i32::MAX)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.base_storage_capacity <= 0 {
            return Err(ConfigError::InvalidEconomy(
                "base_storage_capacity must be positive".to_string(),
            ));
        }
        for kind in tol_model::ResourceKind::ALL {
            let stock = self.starting_resources.get(kind);
            if stock.amount < 0 || stock.capacity <= 0 {
                return Err(ConfigError::InvalidEconomy(format!(
                    "starting {} stock is invalid",
                    kind.name()
                )));
            }
        }
        if self.max_queue_items == 0 {
            return Err(ConfigError::InvalidEconomy(
                "max_queue_items must be positive".to_string(),
            ));
        }
        if !(0..=100).contains(&self.population_growth_percent_per_hour)
            || !(0..=100).contains(&self.starvation_population_loss_percent_per_hour)
        {
            return Err(ConfigError::InvalidEconomy(
                "population percentages must be between 0 and 100".to_string(),
            ));
        }
        if !(0..=100).contains(&self.cancel_refund_percent) {
            return Err(ConfigError::InvalidEconomy(
                "cancel_refund_percent must be between 0 and 100".to_string(),
            ));
        }
        self.military.validate()?;
        self.refuge.validate()?;
        self.territory.validate()?;
        self.social.validate()?;
        if self.settlement_levels.is_empty() || self.settlement_levels.len() > 10 {
            return Err(ConfigError::InvalidEconomy(
                "settlement_levels must define between 1 and 10 levels".to_string(),
            ));
        }
        for kind in BuildingKind::ALL {
            let def = self.building(kind).ok_or_else(|| {
                ConfigError::InvalidEconomy(format!("missing building {}", kind.name()))
            })?;
            if def.levels.is_empty() {
                return Err(ConfigError::InvalidEconomy(format!(
                    "building {} has no levels",
                    kind.name()
                )));
            }
            for level in &def.levels {
                let costs = ResourceKind::ALL.map(|resource| level.cost.get(resource));
                if level.build_seconds <= 0
                    || level.workers < 0
                    || level.storage_bonus < 0
                    || level.housing < 0
                    || level.upkeep_gold < 0
                    || level.extract_per_richness < 0
                    || level.fortification_percent < 0
                    || level.militia < 0
                    || costs.iter().any(|value| *value < 0)
                    || level.produces.is_some_and(|(_, rate)| rate <= 0)
                {
                    return Err(ConfigError::InvalidEconomy(format!(
                        "building {} has an invalid level definition",
                        kind.name()
                    )));
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GameConfig {
    pub world: WorldConfig,
    pub protection: ProtectionConfig,
    pub economy: EconomyConfig,
}

impl GameConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        self.world.validate()?;
        self.protection.validate()?;
        self.economy.validate()?;
        Ok(())
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("invalid world configuration: {0}")]
    InvalidWorld(String),
    #[error("invalid protection configuration: {0}")]
    InvalidProtection(String),
    #[error("invalid economy configuration: {0}")]
    InvalidEconomy(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid() {
        GameConfig::default().validate().unwrap();
    }

    #[test]
    fn default_economy_defines_every_building() {
        let economy = EconomyConfig::default();
        for kind in BuildingKind::ALL {
            assert!(economy.building_level(kind, 1).is_some());
        }
        assert!(economy.building_level(BuildingKind::Farm, 0).is_none());
        assert!(economy.building_level(BuildingKind::Farm, 4).is_none());
        assert_eq!(economy.max_settlement_level(), 5);
    }

    #[test]
    fn economy_round_trips_through_json() {
        let json = serde_json::to_string(&EconomyConfig::default()).unwrap();
        let parsed = EconomyConfig::from_json(&json).unwrap();
        assert_eq!(parsed.max_queue_items, 2);
        assert_eq!(parsed.settlement_levels.len(), 5);
        assert!(EconomyConfig::from_json("{}").is_err());
    }

    #[test]
    fn json_overrides_are_validated() {
        let mut value = serde_json::to_value(EconomyConfig::default()).unwrap();
        value["cancel_refund_percent"] = 250.into();
        assert!(EconomyConfig::from_json(&value.to_string()).is_err());
        value["cancel_refund_percent"] = 80.into();
        assert_eq!(
            EconomyConfig::from_json(&value.to_string())
                .unwrap()
                .cancel_refund_percent,
            80
        );
    }

    #[test]
    fn military_defaults_are_valid_and_old_files_still_load() {
        let mut value = serde_json::to_value(EconomyConfig::default()).unwrap();
        value.as_object_mut().unwrap().remove("military");
        let parsed = EconomyConfig::from_json(&value.to_string()).unwrap();
        assert_eq!(parsed.military.max_move_distance, 256);

        value["military"] = serde_json::to_value(MilitaryConfig {
            plunder_percent: 101,
            ..MilitaryConfig::default()
        })
        .unwrap();
        assert!(EconomyConfig::from_json(&value.to_string()).is_err());
    }

    #[test]
    fn rejects_bad_refund_percent() {
        let economy = EconomyConfig {
            cancel_refund_percent: 101,
            ..EconomyConfig::default()
        };
        assert!(economy.validate().is_err());
    }

    #[test]
    fn rejects_inverted_protection_window() {
        let config = ProtectionConfig {
            beginner_hours: 100,
            max_hours: 10,
        };
        assert!(config.validate().is_err());
    }

    #[test]
    fn rejects_tiny_chunks() {
        let world = WorldConfig {
            chunk_size: 1,
            ..WorldConfig::default()
        };
        assert!(world.validate().is_err());
    }

    #[test]
    fn chunk_counts_round_up() {
        let world = WorldConfig {
            width: 250,
            height: 100,
            chunk_size: 16,
            ..WorldConfig::default()
        };
        assert_eq!(world.chunks_x(), 16);
        assert_eq!(world.chunks_y(), 7);
        assert_eq!(world.chunk_x_bounds(), (-4, 15));
        assert_eq!(world.chunk_y_bounds(), (0, 6));
    }
}
