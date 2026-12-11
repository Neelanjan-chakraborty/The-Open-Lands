//! Server-authoritative offline resource accrual.
//!
//! Production is a pure function of a stored amount, capacity, hourly rate, and
//! elapsed server time. This makes it safe to apply lazily on read or inside a
//! transaction after an action; the client never supplies the clock.

use chrono::{DateTime, Utc};
use thiserror::Error;
use tol_config::{EconomyConfig, ResourceCost};
use tol_model::{BuildingKind, ResourceKind, ResourceStock};

pub const RESOURCE_COUNT: usize = ResourceKind::ALL.len();
pub const SECONDS_PER_HOUR: i64 = 3_600;

/// Food each worker needs per hour before happiness starts to fall.
pub const FOOD_PER_WORKER_PER_HOUR: i64 = 2;

/// Accrue whole resource units for `elapsed_seconds`, capped at `capacity`.
///
/// Negative rates, negative elapsed time, and already-full stores are handled
/// without panics. A tiny positive elapsed interval may produce zero units.
#[must_use]
pub fn accrue(amount: i64, capacity: i64, production_per_hour: i64, elapsed_seconds: i64) -> i64 {
    let amount = amount.max(0).min(capacity.max(0));
    if elapsed_seconds <= 0 || production_per_hour <= 0 || amount >= capacity {
        return amount;
    }

    let produced = (i128::from(production_per_hour) * i128::from(elapsed_seconds)) / 3_600;
    amount
        .saturating_add(i64::try_from(produced).unwrap_or(i64::MAX))
        .min(capacity)
}

#[must_use]
pub fn accrue_since(stock: &ResourceStock, last_updated: DateTime<Utc>, now: DateTime<Utc>) -> i64 {
    accrue(
        stock.amount,
        stock.capacity,
        stock.production_per_hour,
        (now - last_updated).num_seconds(),
    )
}

/// Accrue with a sub-unit remainder so repeated settling never loses production.
///
/// `remainder` is in unit-seconds (`rate * seconds` modulo one hour). Settling
/// at any set of boundaries produces the same total as settling once. Positive
/// rates stop at `capacity`; an amount already above capacity (after storage
/// shrinks) is kept but does not grow. Negative rates (upkeep) drain to zero.
#[must_use]
pub fn accrue_with_remainder(
    amount: i64,
    capacity: i64,
    production_per_hour: i64,
    remainder: i64,
    elapsed_seconds: i64,
) -> (i64, i64) {
    let amount = amount.max(0);
    let remainder = remainder.clamp(0, SECONDS_PER_HOUR - 1);
    if elapsed_seconds <= 0 || production_per_hour == 0 {
        return (amount, remainder);
    }

    let total =
        i128::from(remainder) + i128::from(production_per_hour) * i128::from(elapsed_seconds);
    let hour = i128::from(SECONDS_PER_HOUR);
    let delta = total.div_euclid(hour);
    let left = i64::try_from(total.rem_euclid(hour)).unwrap_or(0);

    if production_per_hour > 0 {
        if amount >= capacity {
            return (amount, 0);
        }
        let next = i64::try_from(i128::from(amount) + delta).unwrap_or(i64::MAX);
        if next >= capacity {
            (capacity, 0)
        } else {
            (next, left)
        }
    } else {
        let next = i128::from(amount) + delta;
        if next <= 0 {
            (0, 0)
        } else {
            (i64::try_from(next).unwrap_or(i64::MAX), left)
        }
    }
}

/// One resource pool as persisted: the lazy-accrual cursor is `updated_at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StockState {
    pub amount: i64,
    pub capacity: i64,
    pub rate: i64,
    pub remainder: i64,
    pub updated_at: DateTime<Utc>,
}

/// Advance every pool to `to` using the rates and capacities in `derived`.
///
/// The cursor moves by whole seconds only, so sub-second time is never lost
/// between settles. Calling this at completion boundaries in order, then at
/// `now`, yields the same result regardless of when the player last polled.
pub fn advance(stocks: &mut [StockState; RESOURCE_COUNT], derived: &Derived, to: DateTime<Utc>) {
    for (index, stock) in stocks.iter_mut().enumerate() {
        stock.capacity = derived.capacity[index];
        stock.rate = derived.rates[index];
        let elapsed = (to - stock.updated_at).num_seconds();
        if elapsed > 0 {
            (stock.amount, stock.remainder) = accrue_with_remainder(
                stock.amount,
                stock.capacity,
                stock.rate,
                stock.remainder,
                elapsed,
            );
            stock.updated_at += chrono::TimeDelta::seconds(elapsed);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnedBuilding {
    pub kind: BuildingKind,
    pub level: i32,
    /// Output in percent: 100 intact, lower while damaged by conquest.
    pub output_percent: i64,
    /// What an extractor pulls from the ground per hour at full output.
    pub extract: Option<(ResourceKind, i64)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Derived {
    /// Effective hourly rates after the happiness multiplier, by resource index.
    pub rates: [i64; RESOURCE_COUNT],
    pub capacity: [i64; RESOURCE_COUNT],
    pub population_cap: i64,
    pub population_used: i64,
    pub happiness: u8,
    pub multiplier_percent: i64,
    pub supply_bonus: i32,
}

/// Derive rates, capacity, population, and happiness from completed state.
#[must_use]
pub fn derive(
    config: &EconomyConfig,
    settlement_level: i32,
    buildings: &[OwnedBuilding],
    food_upkeep: i64,
    bonus_percent: i64,
) -> Derived {
    let level = config.settlement_level(settlement_level);
    let mut gross = [0_i64; RESOURCE_COUNT];
    let mut storage = config.base_storage_capacity + level.map_or(0, |def| def.storage_bonus);
    let mut population_cap = level.map_or(0, |def| def.population_base);
    let mut population_used = 0_i64;
    let mut gold_upkeep = 0_i64;

    for building in buildings {
        let Some(def) = config.building_level(building.kind, building.level) else {
            continue;
        };
        population_used += def.workers;
        population_cap += def.housing;
        storage += def.storage_bonus;
        if let Some((resource, rate)) = def.produces {
            gross[resource.index()] += rate * building.output_percent.clamp(0, 100) / 100;
        }
        if let Some((resource, rate)) = building.extract {
            gross[resource.index()] += rate * building.output_percent.clamp(0, 100) / 100;
        }
        gold_upkeep += def.upkeep_gold;
    }

    let happiness = happiness(
        population_cap,
        population_used,
        gross[ResourceKind::Food.index()],
    );
    let multiplier_percent = production_multiplier_percent(happiness);
    let mut rates = gross
        .map(|rate| rate * multiplier_percent / 100 * (100 + bonus_percent.clamp(-90, 500)) / 100);
    rates[ResourceKind::Food.index()] -= food_upkeep.max(0);
    rates[ResourceKind::Gold.index()] -= gold_upkeep;

    Derived {
        rates,
        capacity: [storage; RESOURCE_COUNT],
        population_cap,
        population_used,
        happiness,
        multiplier_percent,
        supply_bonus: level.map_or(0, |def| def.supply_bonus),
    }
}

/// Army supply consumed by `troops`.
#[must_use]
pub fn army_supply(config: &tol_config::MilitaryConfig, troops: &tol_model::Troops) -> i64 {
    tol_model::UnitKind::ALL
        .iter()
        .map(|kind| {
            config
                .unit(*kind)
                .map_or(0, |def| def.supply * i64::from(troops.get(*kind)))
        })
        .sum()
}

/// Food per hour the standing army eats.
#[must_use]
pub fn army_upkeep(config: &tol_config::MilitaryConfig, troops: &tol_model::Troops) -> i64 {
    tol_model::UnitKind::ALL
        .iter()
        .map(|kind| {
            config.unit(*kind).map_or(0, |def| {
                def.upkeep_food_per_hour * i64::from(troops.get(*kind))
            })
        })
        .sum()
}

/// Cost of recruiting `count` units of one kind.
#[must_use]
pub fn recruit_cost(
    config: &tol_config::MilitaryConfig,
    kind: tol_model::UnitKind,
    count: i32,
) -> Option<ResourceCost> {
    Some(config.unit(kind)?.cost.scaled(i64::from(count), 1))
}

/// Whole seconds until a stock of `amount` is empty at a negative `rate`,
/// given the sub-unit `remainder` already accumulated.
#[must_use]
pub fn seconds_to_empty(amount: i64, remainder: i64, rate: i64) -> i64 {
    if rate >= 0 {
        return i64::MAX;
    }
    let owed =
        i128::from(amount.max(0)) * i128::from(SECONDS_PER_HOUR) + i128::from(remainder.max(0));
    let per_second = i128::from(rate.unsigned_abs());
    i64::try_from((owed + per_second - 1) / per_second).unwrap_or(i64::MAX)
}

/// Troops lost in one round of starvation desertion. Rounds up, so even a
/// lone soldier eventually leaves.
#[must_use]
pub fn desertion_losses(troops: &tol_model::Troops, percent: i64) -> tol_model::Troops {
    let lose = |count: i32| {
        if count <= 0 || percent <= 0 {
            return 0;
        }
        let share = (i64::from(count) * percent.min(100) + 99) / 100;
        i32::try_from(share.max(1)).unwrap_or(count).min(count)
    };
    tol_model::Troops::new(
        lose(troops.spearmen),
        lose(troops.archers),
        lose(troops.cavalry),
    )
}

/// Happiness in `0..=100` from housing pressure and food coverage.
#[must_use]
pub fn happiness(population_cap: i64, population_used: i64, food_per_hour: i64) -> u8 {
    let mut score = 70_i64;

    score += if population_cap <= 0 {
        if population_used > 0 { -30 } else { 0 }
    } else {
        match population_used * 100 / population_cap {
            ..=50 => 15,
            51..=80 => 5,
            81..=100 => 0,
            _ => -20,
        }
    };

    let needed = population_used * FOOD_PER_WORKER_PER_HOUR;
    score += if food_per_hour >= needed {
        15
    } else {
        -((needed - food_per_hour) * 30 / needed).min(30)
    };

    u8::try_from(score.clamp(0, 100)).unwrap_or(0)
}

/// Production multiplier from 50% (miserable) to 110% (thriving).
#[must_use]
pub fn production_multiplier_percent(happiness: u8) -> i64 {
    50 + i64::from(happiness.min(100)) * 60 / 100
}

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum EconomyRejection {
    #[error("not enough resources")]
    InsufficientResources,
    #[error("the construction queue is full")]
    QueueFull,
    #[error("not enough free population")]
    InsufficientPopulation,
    #[error("already at the maximum level")]
    MaxLevel,
    #[error("upgrade requirements are not met")]
    RequirementUnmet,
}

pub fn check_cost(
    amounts: &[i64; RESOURCE_COUNT],
    cost: &ResourceCost,
) -> Result<(), EconomyRejection> {
    if ResourceKind::ALL
        .iter()
        .any(|kind| amounts[kind.index()] < cost.get(*kind))
    {
        return Err(EconomyRejection::InsufficientResources);
    }
    Ok(())
}

pub fn check_queue(pending: usize, max: usize) -> Result<(), EconomyRejection> {
    if pending >= max {
        return Err(EconomyRejection::QueueFull);
    }
    Ok(())
}

/// Millionths of a person: the unit of `population_remainder`.
pub const POPULATION_SCALE: i64 = 1_000_000;

/// Advance a settlement's population by `seconds`.
///
/// While food production is positive the population closes
/// `population_growth_percent_per_hour` of the gap to `cap` per hour; while the store is empty
/// (`starving`) `starvation_population_loss_percent_per_hour` of it leaves per hour. It never exceeds the
/// cap (a lost house sends people away at once). `remainder` carries the
/// fraction of a person between calls, in millionths.
#[must_use]
pub fn grow_population(
    config: &EconomyConfig,
    population: i64,
    remainder: i64,
    cap: i64,
    food_per_hour: i64,
    starving: bool,
    seconds: i64,
) -> (i64, i64) {
    let growth_percent = config.population_growth_percent_per_hour;
    let loss_percent = config.starvation_population_loss_percent_per_hour;
    let cap = cap.max(0);
    let population = population.clamp(0, cap);
    if seconds <= 0 {
        return (population, remainder);
    }
    // Exact exponential approach, so the result does not depend on how often
    // the player happens to be settled.
    let hours = seconds as f64 / 3_600.0;
    let scale = POPULATION_SCALE as f64;
    let now = population as f64 * scale + remainder.clamp(0, POPULATION_SCALE - 1) as f64;
    let next = if starving {
        now * (1.0 - loss_percent as f64 / 100.0).powf(hours)
    } else if food_per_hour > 0 {
        let gap = cap as f64 * scale - now;
        cap as f64 * scale - gap * (1.0 - growth_percent as f64 / 100.0).powf(hours)
    } else {
        now
    };
    #[allow(clippy::cast_possible_truncation)]
    let total = next.round() as i64;
    let people = total.div_euclid(POPULATION_SCALE);
    let left = total.rem_euclid(POPULATION_SCALE);
    if people >= cap {
        (cap, 0)
    } else if people < 0 {
        (0, 0)
    } else {
        (people, left)
    }
}

pub fn check_population(
    population_cap: i64,
    workers_in_use_or_reserved: i64,
    workers_needed: i64,
) -> Result<(), EconomyRejection> {
    if population_cap - workers_in_use_or_reserved < workers_needed {
        return Err(EconomyRejection::InsufficientPopulation);
    }
    Ok(())
}

pub fn check_level_cap(current: i32, max: i32) -> Result<(), EconomyRejection> {
    if current >= max {
        return Err(EconomyRejection::MaxLevel);
    }
    Ok(())
}

pub fn check_buildings_required(owned: usize, required: usize) -> Result<(), EconomyRejection> {
    if owned < required {
        return Err(EconomyRejection::RequirementUnmet);
    }
    Ok(())
}

/// Resources returned when a pending construction item is cancelled.
#[must_use]
pub fn refund(cost: &ResourceCost, percent: i64) -> ResourceCost {
    cost.scaled(percent.clamp(0, 100), 100)
}

#[cfg(test)]
mod tests {
    #[test]
    fn population_grows_toward_the_cap_and_stops_there() {
        let (one_hour, _) = grow_population(&EconomyConfig::default(), 10, 0, 30, 5, false, 3_600);
        assert_eq!(one_hour, 14);
        let (later, _) =
            grow_population(&EconomyConfig::default(), 10, 0, 30, 5, false, 30 * 3_600);
        assert_eq!(later, 29, "approaches the cap");
        // Two half-hour settles land where one hour does.
        let (half, rest) = grow_population(&EconomyConfig::default(), 10, 0, 30, 5, false, 1_800);
        let (twice, _) =
            grow_population(&EconomyConfig::default(), half, rest, 30, 5, false, 1_800);
        assert_eq!(twice, one_hour);
        let (no_food, _) = grow_population(&EconomyConfig::default(), 10, 0, 30, 0, false, 3_600);
        assert_eq!(no_food, 10);
        assert_eq!(
            grow_population(&EconomyConfig::default(), 40, 0, 30, 5, false, 1).0,
            30
        );
    }

    #[test]
    fn starvation_drives_people_away() {
        let (left, _) = grow_population(&EconomyConfig::default(), 100, 0, 100, -5, true, 3_600);
        assert_eq!(left, 95);
        let (small, rest) = grow_population(&EconomyConfig::default(), 10, 0, 30, 5, false, 60);
        assert_eq!(small, 10);
        assert!(rest > 0, "fractions carry over");
    }

    use super::*;
    use chrono::TimeDelta;

    #[test]
    fn no_change_without_elapsed_time() {
        assert_eq!(accrue(10, 100, 60, 0), 10);
        assert_eq!(accrue(10, 100, 60, -100), 10);
    }

    #[test]
    fn accrues_full_hours() {
        assert_eq!(accrue(10, 100, 60, 3_600), 70);
        assert_eq!(accrue(10, 100, 60, 7_200), 100);
    }

    #[test]
    fn caps_at_capacity() {
        assert_eq!(accrue(95, 100, 60, 3_600), 100);
    }

    #[test]
    fn ignores_non_positive_rates() {
        assert_eq!(accrue(10, 100, 0, 3_600), 10);
        assert_eq!(accrue(10, 100, -50, 3_600), 10);
    }

    #[test]
    fn offline_accrual_uses_server_timestamps() {
        let now = Utc::now();
        let stock = ResourceStock::new(5, 5_000, 100);
        let one_day_ago = now - TimeDelta::hours(24);
        assert_eq!(accrue_since(&stock, one_day_ago, now), 2_405);
    }

    #[test]
    fn remainder_makes_settling_boundary_independent() {
        let (mut amount, mut remainder) = (0, 0);
        for _ in 0..3_600 {
            (amount, remainder) = accrue_with_remainder(amount, 10_000, 40, remainder, 1);
        }
        assert_eq!(amount, 40);
        assert_eq!(remainder, 0);

        let (once, _) = accrue_with_remainder(0, 10_000, 40, 0, 3_600);
        assert_eq!(once, amount);
    }

    #[test]
    fn advance_is_invariant_to_poll_frequency() {
        let config = EconomyConfig::default();
        let derived = derive(&config, 1, &[building(BuildingKind::Farm, 1)], 0, 0);
        let start = Utc::now();
        let fresh = StockState {
            amount: 0,
            capacity: 1_000,
            rate: 0,
            remainder: 0,
            updated_at: start,
        };

        let mut once = [fresh; RESOURCE_COUNT];
        advance(&mut once, &derived, start + TimeDelta::seconds(7_201));

        let mut often = [fresh; RESOURCE_COUNT];
        for step in 1..=7_201 {
            advance(&mut often, &derived, start + TimeDelta::seconds(step));
        }
        assert_eq!(once[0].amount, often[0].amount);
        assert_eq!(once[0].remainder, often[0].remainder);
        assert!(once[0].amount > 0);
    }

    #[test]
    fn remainder_resets_at_capacity() {
        assert_eq!(accrue_with_remainder(99, 100, 3_600, 10, 5), (100, 0));
        assert_eq!(accrue_with_remainder(100, 100, 60, 5, 100), (100, 0));
    }

    #[test]
    fn overflow_above_capacity_is_kept_but_does_not_grow() {
        assert_eq!(
            accrue_with_remainder(1_200, 1_000, 60, 5, 3_600),
            (1_200, 0)
        );
    }

    #[test]
    fn negative_rates_drain_to_zero() {
        assert_eq!(accrue_with_remainder(10, 1_000, -60, 0, 3_600), (0, 0));
        let (amount, remainder) = accrue_with_remainder(10, 1_000, -1, 0, 1);
        assert_eq!((amount, remainder), (9, 3_599));
    }

    #[test]
    fn remainder_ignores_zero_rate() {
        assert_eq!(accrue_with_remainder(5, 100, 0, 7, 1_000), (5, 7));
    }

    fn building(kind: BuildingKind, level: i32) -> OwnedBuilding {
        OwnedBuilding {
            kind,
            level,
            output_percent: 100,
            extract: None,
        }
    }

    #[test]
    fn empty_settlement_has_base_capacity_and_no_production() {
        let config = EconomyConfig::default();
        let derived = derive(&config, 1, &[], 0, 0);
        assert_eq!(derived.rates, [0; 4]);
        assert_eq!(derived.capacity, [1_000; 4]);
        assert_eq!(derived.population_cap, 6);
        assert_eq!(derived.population_used, 0);
    }

    #[test]
    fn buildings_add_production_storage_and_housing() {
        let config = EconomyConfig::default();
        let derived = derive(
            &config,
            1,
            &[
                building(BuildingKind::Farm, 2),
                building(BuildingKind::House, 1),
                building(BuildingKind::Storehouse, 1),
            ],
            0,
            0,
        );
        assert_eq!(derived.population_cap, 6 + 4);
        assert_eq!(derived.population_used, 2 + 1);
        assert_eq!(derived.capacity[0], 1_500);
        let gross = 80;
        assert_eq!(
            derived.rates[ResourceKind::Food.index()],
            gross * derived.multiplier_percent / 100
        );
    }

    #[test]
    fn overcrowding_and_hunger_reduce_happiness() {
        let content = happiness(10, 4, 100);
        let hungry = happiness(10, 4, 0);
        let crowded = happiness(10, 12, 100);
        assert!(hungry < content);
        assert!(crowded < content);
        assert!(happiness(0, 5, 0) <= 100);
    }

    #[test]
    fn upkeep_reduces_food_and_supply_counts_units() {
        let config = EconomyConfig::default();
        let troops = tol_model::Troops::new(4, 2, 1);
        let upkeep = army_upkeep(&config.military, &troops);
        assert_eq!(upkeep, 4 + 2 + 2);
        assert_eq!(army_supply(&config.military, &troops), 4 + 2 + 2);

        let derived = derive(&config, 1, &[building(BuildingKind::Farm, 1)], upkeep, 0);
        let without = derive(&config, 1, &[building(BuildingKind::Farm, 1)], 0, 0);
        assert_eq!(derived.rates[0], without.rates[0] - upkeep);
        let starving = derive(&config, 1, &[], upkeep, 0);
        assert_eq!(starving.rates[0], -upkeep);
    }

    #[test]
    fn starvation_timing_and_desertion_rounding() {
        assert_eq!(seconds_to_empty(10, 0, -10), 3_600);
        assert_eq!(seconds_to_empty(0, 0, -10), 0);
        assert_eq!(seconds_to_empty(1, 0, -3_600), 1);
        assert_eq!(seconds_to_empty(5, 0, 1), i64::MAX);
        let (amount, _) = accrue_with_remainder(7, 100, -7, 100, seconds_to_empty(7, 100, -7));
        assert_eq!(amount, 0);

        let losses = desertion_losses(&tol_model::Troops::new(1, 10, 0), 10);
        assert_eq!((losses.spearmen, losses.archers, losses.cavalry), (1, 1, 0));
        let all = desertion_losses(&tol_model::Troops::new(3, 0, 0), 100);
        assert_eq!(all.spearmen, 3);
        assert!(desertion_losses(&tol_model::Troops::new(5, 5, 5), 0).is_empty());
    }

    #[test]
    fn refuge_bonus_scales_production_only() {
        let config = EconomyConfig::default();
        let farm = [building(BuildingKind::Farm, 1)];
        let plain = derive(&config, 1, &farm, 0, 0);
        let boosted = derive(&config, 1, &farm, 0, 50);
        assert!(boosted.rates[0] > plain.rates[0]);
        assert_eq!(boosted.capacity, plain.capacity);
        assert!(derive(&config, 1, &farm, 0, -20).rates[0] < plain.rates[0]);
    }

    #[test]
    fn damaged_buildings_and_occupation_reduce_output() {
        let config = EconomyConfig::default();
        let farm = |output_percent| {
            [OwnedBuilding {
                kind: BuildingKind::Farm,
                level: 1,
                output_percent,
                extract: None,
            }]
        };
        let healthy = derive(&config, 1, &farm(100), 0, 0).rates[0];
        let damaged = derive(&config, 1, &farm(50), 0, 0).rates[0];
        let occupied = derive(&config, 1, &farm(100), 0, -50).rates[0];
        assert!(damaged < healthy && occupied < healthy);
        assert_eq!(damaged * 2, healthy);
        assert!(
            derive(&config, 1, &farm(100), 0, -500).rates[0] > 0,
            "never zeroed"
        );
    }

    #[test]
    fn multiplier_is_bounded() {
        assert_eq!(production_multiplier_percent(0), 50);
        assert_eq!(production_multiplier_percent(100), 110);
        assert_eq!(production_multiplier_percent(250), 110);
    }

    #[test]
    fn command_checks_reject_invalid_transitions() {
        let cost = ResourceCost {
            food: 0,
            wood: 100,
            stone: 0,
            gold: 0,
        };
        assert_eq!(
            check_cost(&[0, 99, 0, 0], &cost),
            Err(EconomyRejection::InsufficientResources)
        );
        assert_eq!(check_cost(&[0, 100, 0, 0], &cost), Ok(()));
        assert_eq!(check_queue(2, 2), Err(EconomyRejection::QueueFull));
        assert_eq!(check_queue(1, 2), Ok(()));
        assert_eq!(
            check_population(6, 5, 2),
            Err(EconomyRejection::InsufficientPopulation)
        );
        assert_eq!(check_level_cap(5, 5), Err(EconomyRejection::MaxLevel));
        assert_eq!(
            check_buildings_required(1, 2),
            Err(EconomyRejection::RequirementUnmet)
        );
    }

    #[test]
    fn refund_rounds_down() {
        let cost = ResourceCost {
            food: 0,
            wood: 25,
            stone: 3,
            gold: 1,
        };
        let refunded = refund(&cost, 50);
        assert_eq!((refunded.wood, refunded.stone, refunded.gold), (12, 1, 0));
    }
}
